//! Drift notifications: Slack webhook and GitHub Issues.

use super::COMMENT_MAX_CHARS;
use crate::engine::{PlanSummary, plan_summary_table};
use crate::github::GithubClient;
use crate::util::truncate_chars;
use async_trait::async_trait;

/// Resource rows shown in a Slack message before "… and N more".
const SLACK_MAX_ROWS: usize = 20;
/// Characters of plan output kept in the single Slack message.
const SLACK_PLAN_CHARS: usize = 2_500;
/// Characters of error output kept in a Slack failure message (the tail).
const SLACK_ERROR_CHARS: usize = 1_500;
/// Chunk size for the full-plan Slack mode (one code block per message).
const SLACK_CHUNK_CHARS: usize = 3_800;

/// The project a drift notification is about, with the run it came from.
pub struct DriftTarget<'a> {
    pub project: &'a str,
    pub dir: &'a str,
    pub workspace: &'a str,
    pub repo: &'a str,
    /// Link to the workflow run; `None` outside GitHub Actions.
    pub run_url: Option<&'a str>,
    pub now: chrono::DateTime<chrono::Utc>,
    pub timezone: chrono_tz::Tz,
}

impl DriftTarget<'_> {
    fn now_human(&self) -> String {
        super::comment::format_time(self.now, self.timezone)
    }
}

/// Outcome of one drift run, for the optional run summary.
pub struct DriftRunSummary<'a> {
    pub repo: &'a str,
    pub run_url: Option<&'a str>,
    pub checked: usize,
    /// (project, short change summary)
    pub drifted: Vec<(String, String)>,
    pub failed: Vec<String>,
}

impl DriftRunSummary<'_> {
    pub fn is_quiet(&self) -> bool {
        self.drifted.is_empty() && self.failed.is_empty()
    }
    fn clean(&self) -> usize {
        self.checked
            .saturating_sub(self.drifted.len())
            .saturating_sub(self.failed.len())
    }
}

#[async_trait]
pub trait DriftNotifier: Send + Sync {
    async fn notify(
        &self,
        target: &DriftTarget<'_>,
        summary: &PlanSummary,
        plan: &str,
    ) -> anyhow::Result<()>;
    async fn notify_error(&self, target: &DriftTarget<'_>, error: &str) -> anyhow::Result<()>;
    /// One message for the whole run; notifiers without a place for it do nothing.
    async fn notify_run(&self, _run: &DriftRunSummary<'_>) -> anyhow::Result<()> {
        Ok(())
    }
    fn name(&self) -> &'static str;
}

pub struct SlackWebhook {
    url: String,
    prefix: String,
    /// Post the whole plan, split over several messages, after the summary.
    full_plan: bool,
    /// Wakeup word used in the `apply` hint.
    wakeup_word: String,
    http: reqwest::Client,
}

impl SlackWebhook {
    pub fn new(url: &str, prefix: Option<&str>) -> Self {
        Self {
            url: url.to_string(),
            prefix: prefix.map(|text| format!("{text}\n")).unwrap_or_default(),
            full_plan: false,
            wakeup_word: "digger".to_string(),
            http: reqwest::Client::new(),
        }
    }

    pub fn with_full_plan(mut self, full_plan: bool) -> Self {
        self.full_plan = full_plan;
        self
    }

    pub fn with_wakeup_word(mut self, word: &str) -> Self {
        self.wakeup_word = word.to_string();
        self
    }

    async fn send(&self, text: &str) -> anyhow::Result<()> {
        let resp = self
            .http
            .post(&self.url)
            .json(&serde_json::json!({ "text": text }))
            .send()
            .await?;
        if !resp.status().is_success() {
            anyhow::bail!("slack webhook returned {}", resp.status());
        }
        Ok(())
    }

    fn where_line(target: &DriftTarget<'_>) -> String {
        format!(
            "*Repository:* {}  ·  *Directory:* `{}`  ·  *Workspace:* {}",
            target.repo, target.dir, target.workspace
        )
    }

    fn run_link(url: Option<&str>) -> Option<String> {
        url.map(|u| format!("<{u}|Workflow run>"))
    }
}

/// Escape the three characters Slack treats as control sequences in `text`.
pub fn mrkdwn_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Resource rows as a Slack bullet list, capped at `max` rows.
fn slack_rows(summary: &PlanSummary, max: usize) -> String {
    let mut out = String::new();
    for (addr, action) in summary.rows.iter().take(max) {
        let icons: Vec<&str> = action
            .split('+')
            .map(|a| match a {
                "create" => "➕",
                "update" => "🔄",
                "delete" => "❌",
                "replace" => "♻️",
                "import" => "📥",
                "forget" => "📤",
                "moved" => "📦",
                other => other,
            })
            .collect();
        out.push_str(&format!("{} `{}`\n", icons.join(""), mrkdwn_escape(addr)));
    }
    if summary.rows.len() > max {
        out.push_str(&format!("… and {} more\n", summary.rows.len() - max));
    }
    if summary.output_changes > 0 {
        out.push_str(&format!("_outputs_: {} changed\n", summary.output_changes));
    }
    out
}

/// Split `text` into chunks of at most `max` characters on line boundaries,
/// wrapping each chunk in a code fence.
pub fn split_code_blocks(text: &str, max: usize) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    for line in text.lines() {
        if current.chars().count() + line.chars().count() + 1 > max && !current.is_empty() {
            parts.push(format!("```\n{}\n```", current.trim_end()));
            current.clear();
        }
        current.push_str(line);
        current.push('\n');
    }
    if !current.trim().is_empty() {
        parts.push(format!("```\n{}\n```", current.trim_end()));
    }
    parts
}

/// The last `max` characters of `s`, cut at a line boundary when possible.
fn tail_chars(s: &str, max: usize) -> String {
    let total = s.chars().count();
    if total <= max {
        return s.to_string();
    }
    let skip = total - max;
    let tail: String = s.chars().skip(skip).collect();
    match tail.find('\n') {
        Some(i) if i + 1 < tail.len() => format!("...\n{}", &tail[i + 1..]),
        _ => format!("...\n{}", tail),
    }
}

#[async_trait]
impl DriftNotifier for SlackWebhook {
    async fn notify(
        &self,
        target: &DriftTarget<'_>,
        summary: &PlanSummary,
        plan: &str,
    ) -> anyhow::Result<()> {
        let project = target.project;
        let mut text = format!(
            "{}:warning: *Drift detected:* `{}`  ({})\n{}\n\n{}",
            self.prefix,
            project,
            summary.short(),
            Self::where_line(target),
            slack_rows(summary, SLACK_MAX_ROWS),
        );
        let plan = mrkdwn_escape(plan.trim());
        // In full-plan mode the plan follows in separate messages; otherwise
        // an excerpt goes here and the run link stands in for the rest.
        let mut truncated = false;
        if !self.full_plan && !plan.is_empty() {
            let excerpt = truncate_chars(&plan, SLACK_PLAN_CHARS, "\n... (truncated)");
            truncated = excerpt.len() != plan.len();
            text.push_str(&format!("\n```\n{}\n```\n", excerpt));
        }
        let mut footer: Vec<String> = Vec::new();
        if let Some(link) = Self::run_link(target.run_url) {
            footer.push(if truncated {
                format!("Full plan: {link}")
            } else {
                link
            });
        }
        footer.push(format!(
            "Fix: comment `{} apply -p {}` on a PR touching this project",
            self.wakeup_word, project
        ));
        text.push_str(&footer.join("  ·  "));
        self.send(&text).await?;

        if self.full_plan {
            let blocks = split_code_blocks(&plan, SLACK_CHUNK_CHARS);
            for (i, b) in blocks.iter().enumerate() {
                self.send(&format!(
                    "*Project:* `{}` (plan {}/{})\n{}",
                    project,
                    i + 1,
                    blocks.len(),
                    b
                ))
                .await?;
            }
        }
        Ok(())
    }

    async fn notify_error(&self, target: &DriftTarget<'_>, error: &str) -> anyhow::Result<()> {
        let error = error.trim();
        let reason = error.lines().next().unwrap_or("").trim();
        let mut text = format!(
            "{}:x: *Drift check failed:* `{}`\n{}\n*Error:* {}\n```\n{}\n```\n",
            self.prefix,
            target.project,
            Self::where_line(target),
            mrkdwn_escape(reason),
            mrkdwn_escape(&tail_chars(error, SLACK_ERROR_CHARS)),
        );
        if let Some(link) = Self::run_link(target.run_url) {
            text.push_str(&link);
        }
        self.send(&text).await
    }

    async fn notify_run(&self, run: &DriftRunSummary<'_>) -> anyhow::Result<()> {
        if run.is_quiet() {
            return Ok(());
        }
        let mut text = format!(
            ":bar_chart: *Drift check summary:* {}  —  {} projects checked\n",
            run.repo, run.checked
        );
        if !run.drifted.is_empty() {
            let list: Vec<String> = run
                .drifted
                .iter()
                .map(|(p, s)| format!("`{p}` ({s})"))
                .collect();
            text.push_str(&format!(
                ":warning: {} drifted: {}\n",
                run.drifted.len(),
                list.join(", ")
            ));
        }
        if !run.failed.is_empty() {
            let list: Vec<String> = run.failed.iter().map(|p| format!("`{p}`")).collect();
            text.push_str(&format!(
                ":x: {} failed: {}\n",
                run.failed.len(),
                list.join(", ")
            ));
        }
        text.push_str(&format!(":white_check_mark: {} clean\n", run.clean()));
        if let Some(link) = Self::run_link(run.run_url) {
            text.push_str(&link);
        }
        self.send(&text).await
    }

    fn name(&self) -> &'static str {
        "slack"
    }
}

pub struct GithubIssueNotifier {
    github: GithubClient,
    labels: Vec<String>,
    /// Wakeup word used in the `apply` hint of the issue body.
    wakeup_word: String,
    /// Also open an issue when the drift check itself fails.
    issues_on_error: bool,
}

/// Marker carried at the end of a drift issue body, so the next update can
/// keep the first detection time and notice when the changes differ.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct IssueMarker {
    pub first_detected: Option<String>,
    pub changes: Option<String>,
}

impl IssueMarker {
    pub fn parse(body: &str) -> Self {
        static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
        let re = RE.get_or_init(|| {
            regex::Regex::new(
                r#"<!-- nikama-drift: project=\S+ first-detected=(?P<first>\S+) changes="(?P<changes>[^"]*)" -->"#,
            )
            .unwrap()
        });
        match re.captures(body) {
            Some(c) => Self {
                first_detected: Some(c["first"].to_string()),
                changes: Some(c["changes"].to_string()),
            },
            None => Self::default(),
        }
    }

    fn render(project: &str, first_detected: &str, changes: &str) -> String {
        format!(
            "<!-- nikama-drift: project={} first-detected={} changes=\"{}\" -->",
            project, first_detected, changes
        )
    }
}

impl GithubIssueNotifier {
    pub fn new(github: GithubClient, wakeup_word: &str, label_input: &str) -> Self {
        let mut labels: Vec<String> = label_input
            .split(',')
            .map(str::trim)
            .filter(|label| !label.is_empty())
            .map(str::to_owned)
            .collect();
        if labels.is_empty() {
            labels.push("digger".to_string());
        }
        Self {
            github,
            labels,
            wakeup_word: wakeup_word.to_string(),
            issues_on_error: true,
        }
    }

    pub fn with_issues_on_error(mut self, enabled: bool) -> Self {
        self.issues_on_error = enabled;
        self
    }

    fn title(project: &str) -> String {
        format!("Drift detected in project: {}", project)
    }

    fn error_title(project: &str) -> String {
        format!("Drift check failed in project: {}", project)
    }

    fn run_cell(target: &DriftTarget<'_>) -> String {
        match target.run_url {
            Some(url) => format!("{} · [workflow run]({})", target.now_human(), url),
            None => target.now_human(),
        }
    }

    /// Find the open issue with `title` carrying all the labels.
    async fn find(&self, title: &str) -> anyhow::Result<Option<crate::github::client::IssueInfo>> {
        let label_filter = self.labels.join(",");
        let existing = self.github.list_open_issues(Some(&label_filter)).await?;
        Ok(existing.into_iter().find(|i| i.title == title))
    }

    async fn create(
        &self,
        title: &str,
        body: &str,
    ) -> anyhow::Result<crate::github::client::IssueInfo> {
        let labels: Vec<&str> = self.labels.iter().map(String::as_str).collect();
        Ok(self.github.create_issue(title, body, &labels).await?)
    }

    fn drift_body(
        &self,
        target: &DriftTarget<'_>,
        summary: &PlanSummary,
        plan: &str,
        first_detected_iso: &str,
    ) -> String {
        let changes = summary.short();
        let first_human = chrono::DateTime::parse_from_rfc3339(first_detected_iso)
            .map(|t| super::comment::format_time(t.with_timezone(&chrono::Utc), target.timezone))
            .unwrap_or_else(|_| first_detected_iso.to_string());
        let mut head = format!(
            "## :warning: Drift detected in `{project}`\n\n\
             | | |\n|---|---|\n\
             | Repository | `{repo}` |\n\
             | Directory | `{dir}` |\n\
             | Workspace | `{workspace}` |\n\
             | Changes | `{changes}` ({n} resources) |\n\
             | Last detected | {last} |\n\
             | First detected | {first} |\n",
            project = target.project,
            repo = target.repo,
            dir = target.dir,
            workspace = target.workspace,
            changes = changes,
            n = summary.rows.len(),
            last = Self::run_cell(target),
            first = first_human,
        );
        let table = plan_summary_table(summary);
        if !table.is_empty() {
            head.push_str(&format!("\n### Plan summary\n\n{}", table));
        }
        head.push_str(&format!(
            "\n<details><summary><b>{}</b> · plan output ({})</summary>\n\n```terraform\n",
            target.project, changes
        ));
        let tail = format!(
            "\n```\n</details>\n\n### How to fix\n\n\
             - **Apply the code**: open a pull request that touches `{dir}` and comment `{w} apply -p {project}` on it.\n\
             - **Keep the live state**: change the code to match, or revert the manual change, then wait for the next drift check.\n\n\
             This issue is updated on every drift check while the project keeps drifting. Close it once the drift is resolved.\n\n{marker}\n",
            dir = target.dir,
            w = self.wakeup_word,
            project = target.project,
            marker = IssueMarker::render(target.project, first_detected_iso, &changes),
        );
        let budget =
            COMMENT_MAX_CHARS.saturating_sub(head.chars().count() + tail.chars().count() + 200);
        let truncated_note = match target.run_url {
            Some(url) => format!("\n... (truncated, see the [workflow run]({url}))"),
            None => "\n... (truncated)".to_string(),
        };
        format!(
            "{}{}{}",
            head,
            truncate_chars(plan.trim(), budget, &truncated_note),
            tail
        )
    }

    fn error_body(&self, target: &DriftTarget<'_>, error: &str) -> String {
        let error = error.trim();
        let reason = error.lines().next().unwrap_or("").trim();
        let head = format!(
            "## :x: Drift check failed in `{project}`\n\n\
             | | |\n|---|---|\n\
             | Repository | `{repo}` |\n\
             | Directory | `{dir}` |\n\
             | Workspace | `{workspace}` |\n\
             | Error | {reason} |\n\
             | Last failed | {last} |\n\n\
             <details><summary><b>{project}</b> · error</summary>\n\n```\n",
            project = target.project,
            repo = target.repo,
            dir = target.dir,
            workspace = target.workspace,
            reason = reason.replace('|', "\\|"),
            last = Self::run_cell(target),
        );
        let tail = format!(
            "\n```\n</details>\n\n\
             Drift could not be checked for this project. Fix the error and re-run the drift workflow; \
             this issue is updated on every failed check. Close it once the check passes.\n\n\
             <!-- nikama-drift-error: project={} -->\n",
            target.project
        );
        let budget =
            COMMENT_MAX_CHARS.saturating_sub(head.chars().count() + tail.chars().count() + 200);
        format!(
            "{}{}{}",
            head,
            truncate_chars(error, budget, "\n... (truncated)"),
            tail
        )
    }
}

#[async_trait]
impl DriftNotifier for GithubIssueNotifier {
    async fn notify(
        &self,
        target: &DriftTarget<'_>,
        summary: &PlanSummary,
        plan: &str,
    ) -> anyhow::Result<()> {
        let title = Self::title(target.project);
        let now_iso = target
            .now
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        match self.find(&title).await? {
            Some(issue) => {
                let marker = IssueMarker::parse(issue.body.as_deref().unwrap_or(""));
                let first = marker.first_detected.as_deref().unwrap_or(&now_iso);
                let body = self.drift_body(target, summary, plan, first);
                self.github.update_issue_body(issue.number, &body).await?;
                tracing::info!(
                    issue = issue.number,
                    project = target.project,
                    "updated drift issue"
                );
                let changes = summary.short();
                if let Some(previous) = marker.changes.filter(|c| *c != changes) {
                    let run = match target.run_url {
                        Some(url) => format!(" ([workflow run]({url}))"),
                        None => String::new(),
                    };
                    self.github
                        .create_comment(
                            issue.number,
                            &format!(
                                "Drift changed on {}: `{}` → `{}`{}",
                                target.now_human(),
                                previous,
                                changes,
                                run
                            ),
                        )
                        .await?;
                }
            }
            None => {
                let body = self.drift_body(target, summary, plan, &now_iso);
                let created = self.create(&title, &body).await?;
                tracing::info!(
                    issue = created.number,
                    project = target.project,
                    "created drift issue"
                );
            }
        }
        Ok(())
    }

    async fn notify_error(&self, target: &DriftTarget<'_>, error: &str) -> anyhow::Result<()> {
        if !self.issues_on_error {
            tracing::error!(
                project = target.project,
                error,
                "drift detection failed (issues for errors are disabled)"
            );
            return Ok(());
        }
        let title = Self::error_title(target.project);
        let body = self.error_body(target, error);
        match self.find(&title).await? {
            Some(issue) => {
                self.github.update_issue_body(issue.number, &body).await?;
                tracing::info!(
                    issue = issue.number,
                    project = target.project,
                    "updated drift error issue"
                );
            }
            None => {
                let created = self.create(&title, &body).await?;
                tracing::info!(
                    issue = created.number,
                    project = target.project,
                    "created drift error issue"
                );
            }
        }
        Ok(())
    }

    fn name(&self) -> &'static str {
        "github-issue"
    }
}

/// Pick the notifier from the environment.
pub fn from_env(
    github: &GithubClient,
    wakeup_word: &str,
) -> anyhow::Result<Box<dyn DriftNotifier>> {
    if let Some(url) = crate::util::env_first(&[
        "NIKAMA_DRIFT_SLACK_WEBHOOK_URL",
        "INPUT_DRIFT_DETECTION_SLACK_NOTIFICATION_URL",
    ]) {
        let prefix = crate::util::env_opt("NIKAMA_DRIFT_SLACK_NOTIFICATION_PREFIX");
        let full_plan = crate::util::env_is_true("NIKAMA_DRIFT_SLACK_FULL_PLAN");
        return Ok(Box::new(
            SlackWebhook::new(&url, prefix.as_deref())
                .with_full_plan(full_plan)
                .with_wakeup_word(wakeup_word),
        ));
    }
    if crate::util::env_is_true("NIKAMA_DRIFT_GITHUB_ISSUES")
        || crate::util::env_is_true("INPUT_DRIFT_GITHUB_ISSUES")
    {
        let label_input =
            crate::util::env_opt("NIKAMA_DRIFT_GITHUB_ISSUE_LABEL").unwrap_or_default();
        let issues_on_error = crate::util::env_opt("NIKAMA_DRIFT_GITHUB_ISSUES_ON_ERROR")
            .map(|v| !v.trim().eq_ignore_ascii_case("false"))
            .unwrap_or(true);
        return Ok(Box::new(
            GithubIssueNotifier::new(github.clone(), wakeup_word, &label_input)
                .with_issues_on_error(issues_on_error),
        ));
    }
    anyhow::bail!(
        "no drift notification configured: set INPUT_DRIFT_DETECTION_SLACK_NOTIFICATION_URL or INPUT_DRIFT_GITHUB_ISSUES=true"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits() {
        let text = (0..100)
            .map(|i| format!("line {}", i))
            .collect::<Vec<_>>()
            .join("\n");
        let parts = split_code_blocks(&text, 200);
        assert!(parts.len() > 1);
        for p in &parts {
            assert!(p.starts_with("```\n") && p.ends_with("\n```"));
            assert!(p.chars().count() <= 210);
        }
    }

    #[test]
    fn tail_keeps_whole_lines() {
        assert_eq!(tail_chars("abc", 10), "abc");
        assert_eq!(tail_chars("one\ntwo\nthree", 7), "...\nthree");
    }

    #[test]
    fn marker_round_trips() {
        let body = format!(
            "x\n{}\n",
            IssueMarker::render("p", "2026-11-27T00:04:12Z", "+1 ~2 -0 ±1")
        );
        assert_eq!(
            IssueMarker::parse(&body),
            IssueMarker {
                first_detected: Some("2026-11-27T00:04:12Z".into()),
                changes: Some("+1 ~2 -0 ±1".into()),
            }
        );
        assert_eq!(IssueMarker::parse("no marker"), IssueMarker::default());
    }
}
