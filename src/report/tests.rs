//! Report rendering, comment writer and drift notifier tests.

use super::COMMENT_MAX_CHARS;
use super::comment::*;
use super::drift::{
    DriftNotifier, DriftRunSummary, DriftTarget, GithubIssueNotifier, SlackWebhook,
};
use super::writer::ReportWriter;
use crate::config::{CommentMode, ShowEmptyPlans};
use crate::engine::{ApplySummary, Command, PlanSummary};
use crate::github::GithubClient;
use serde_json::json;
use wiremock::matchers::{body_json, body_partial_json, method, path, path_regex, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

const MARKER: &str = "<!-- nikama:run=42:attempt=1 -->";

fn report(command: Command, show: ShowEmptyPlans) -> RunReport {
    let mut r = RunReport::new(
        chrono_tz::UTC,
        MARKER,
        command,
        "https://gh/o/r/actions/runs/42",
        show,
        "nikama",
    );
    r.row_mut("b-empty").status = RowStatus::NoChanges;
    r.row_mut("b-empty").detail_kind = Some(DetailKind::Plan);
    r.row_mut("b-empty").detail = Some("No changes.".into());
    {
        let a = r.row_mut("a-changes");
        a.status = RowStatus::Changes;
        a.plan_summary = Some(PlanSummary {
            create: 1,
            update: 2,
            delete: 3,
            replace: 4,
            ..Default::default()
        });
        a.detail_kind = Some(DetailKind::Plan);
        a.detail = Some("plan body".into());
        a.summary_table = Some("| Resource | Action |\n|---|---|\n| `x` | create |\n".into());
        a.additional_output = Some("extra".into());
    }
    r.row_mut("c-locked").status = RowStatus::LockedByOther(7);
    r.notes.push("a note".into());
    r
}

#[test]
fn plan_table_and_blocks() {
    let body = report(Command::Plan, ShowEmptyPlans::Table)
        .render()
        .remove(0);
    assert!(body.starts_with(MARKER));
    assert!(body.contains("### nikama plan · run [#42](https://gh/o/r/actions/runs/42)"));
    assert!(body.contains("· running"));
    assert!(body.contains("| a-changes | 🟡 changes | 1 | 2 | 3 | 4 |"));
    assert!(body.contains("| b-empty | ✅ no changes |"));
    assert!(body.contains("| c-locked | 🔒 locked by #7 |"));
    assert!(body.contains("**Notes**\n- a note"));
    assert!(body.contains("<b>a-changes</b> · plan output (+1 ~2 -3 ±4)"));
    assert!(body.contains("plan summary"));
    assert!(body.contains("additional output"));
    assert!(!body.contains("<b>b-empty</b>"));
    // Rows are sorted by name.
    assert!(body.find("| a-changes").unwrap() < body.find("| b-empty").unwrap());
}

#[test]
fn finished_header_and_empty_plan_modes() {
    let mut r = report(Command::Plan, ShowEmptyPlans::Hide);
    r.finished = true;
    let body = r.render().remove(0);
    assert!(!body.contains("· running"));
    assert!(!body.contains("| b-empty"));

    let body = report(Command::Plan, ShowEmptyPlans::Details)
        .render()
        .remove(0);
    assert!(body.contains("<b>b-empty</b> · plan output"));
}

#[test]
fn apply_table_uses_apply_summary() {
    let mut r = RunReport::new(
        chrono_tz::UTC,
        MARKER,
        Command::Apply,
        "u",
        ShowEmptyPlans::Table,
        "nikama",
    );
    let row = r.row_mut("p");
    row.status = RowStatus::Applied;
    row.apply_summary = Some(ApplySummary {
        added: 5,
        changed: 1,
        ..Default::default()
    });
    row.detail_kind = Some(DetailKind::Apply);
    row.detail = Some("Apply complete!".into());
    let body = r.render().remove(0);
    assert!(body.contains("| Project | Status | + | ~ | - |\n"));
    assert!(body.contains("| p | ✅ applied | 5 | 1 | 0 |"));
    assert!(body.contains("<b>p</b> · apply output"));
    assert!(!body.contains("planned immediately before apply"));
}

#[test]
fn apply_row_shows_pre_plan_table_when_present() {
    let mut r = RunReport::new(
        chrono_tz::UTC,
        MARKER,
        Command::Apply,
        "u",
        ShowEmptyPlans::Table,
        "nikama",
    );
    let row = r.row_mut("p");
    row.status = RowStatus::Applied;
    row.detail_kind = Some(DetailKind::Apply);
    row.detail = Some("Apply complete!".into());
    row.summary_table = Some("| Resource | Action |\n|---|---|\n| `a.b` | ➕ create |\n".into());
    r.notes.push(
        "p: no plan storage configured; planned immediately before apply (+1 ~0 -0 ±0)".into(),
    );
    let body = r.render().remove(0);
    assert!(body.contains("<summary>plan applied (planned immediately before apply)</summary>"));
    assert!(body.contains("| `a.b` | ➕ create |"));
    assert!(body.contains("**Notes**\n- p: no plan storage configured"));
}

#[test]
fn error_detail_and_failure_flags() {
    let mut r = RunReport::new(
        chrono_tz::UTC,
        MARKER,
        Command::Plan,
        "u",
        ShowEmptyPlans::Table,
        "nikama",
    );
    let row = r.row_mut("p");
    row.status = RowStatus::Failed;
    row.detail_kind = Some(DetailKind::Error);
    row.detail = Some("boom".into());
    assert!(r.any_failed());
    let body = r.render().remove(0);
    assert!(body.contains("<b>p</b> · error"));
    assert!(body.contains("```\nboom\n```"));
    assert!(RowStatus::LockedByOther(1).is_failure());
    assert!(!RowStatus::Skipped("x".into()).is_failure());
    assert!(!RowStatus::Running.is_terminal());
}

#[test]
fn per_project_rendering_has_distinct_markers() {
    let parts = report(Command::Plan, ShowEmptyPlans::Table).render_per_project();
    let names: Vec<&str> = parts.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, vec!["a-changes", "b-empty", "c-locked"]);
    assert!(
        parts[0]
            .1
            .starts_with("<!-- nikama:run=42:attempt=1 project=a-changes -->")
    );
    assert!(parts[0].1.contains("| a-changes |"));
    assert!(!parts[0].1.contains("| b-empty |"));
}

#[test]
fn long_details_are_truncated_with_a_log_link() {
    let mut r = RunReport::new(
        chrono_tz::UTC,
        MARKER,
        Command::Plan,
        "https://run",
        ShowEmptyPlans::Table,
        "nikama",
    );
    let row = r.row_mut("huge");
    row.status = RowStatus::Changes;
    row.detail_kind = Some(DetailKind::Plan);
    row.detail = Some("y".repeat(200_000));
    let parts = r.render();
    assert_eq!(parts.len(), 1);
    assert!(parts[0].len() <= COMMENT_MAX_CHARS);
    assert!(parts[0].contains("truncated, see the [job log](https://run)"));
}

fn github(server: &MockServer) -> GithubClient {
    GithubClient::new("t", "o", "r", Some(&server.uri()))
}

#[tokio::test]
async fn writer_creates_then_edits_single_comment() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/o/r/issues/5/comments"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"id": 1, "body": "unrelated comment"}
        ])))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/o/r/issues/5/comments"))
        .respond_with(
            ResponseTemplate::new(201).set_body_json(json!({"id": 55, "body": "", "html_url": ""})),
        )
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PATCH"))
        .and(path("/repos/o/r/issues/comments/55"))
        .and(body_partial_json(json!({})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id": 55})))
        .expect(1..)
        .mount(&server)
        .await;

    let mut report = RunReport::new(
        chrono_tz::UTC,
        MARKER,
        Command::Plan,
        "u",
        ShowEmptyPlans::Table,
        "nikama",
    );
    report.row_mut("p");
    let (writer, task) = ReportWriter::start(github(&server), 5, report, CommentMode::Single);
    writer.flush().await;
    writer.update(|r| r.row_mut("p").status = RowStatus::Changes);
    writer.finish().await;
    drop(writer);
    task.join().await;

    let reqs = server.received_requests().await.unwrap();
    let posts = reqs.iter().filter(|r| r.method == "POST").count();
    let patches: Vec<_> = reqs.iter().filter(|r| r.method == "PATCH").collect();
    assert_eq!(posts, 1);
    assert!(!patches.is_empty());
    let last: serde_json::Value = serde_json::from_slice(&patches.last().unwrap().body).unwrap();
    let body = last["body"].as_str().unwrap();
    assert!(body.starts_with(MARKER));
    assert!(body.contains("| p | 🟡 changes |"));
    assert!(!body.contains("· running"));
}

#[tokio::test]
async fn writer_reuses_existing_comment_with_marker() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/o/r/issues/5/comments"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"id": 77, "body": format!("{}\nold body", MARKER)}
        ])))
        .mount(&server)
        .await;
    Mock::given(method("PATCH"))
        .and(path("/repos/o/r/issues/comments/77"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id": 77})))
        .expect(1..)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path_regex("/repos/o/r/issues/.*"))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(&server)
        .await;

    let report = RunReport::new(
        chrono_tz::UTC,
        MARKER,
        Command::Plan,
        "u",
        ShowEmptyPlans::Table,
        "nikama",
    );
    let (writer, task) = ReportWriter::start(github(&server), 5, report, CommentMode::Single);
    writer.finish().await;
    drop(writer);
    task.join().await;
}

#[tokio::test]
async fn writer_finish_stops_task_while_clones_are_alive() {
    // Regression: `RunContext` keeps a `ReportWriter` clone alive while the
    // caller joins the task. Without an explicit close message the task
    // waits for the channel to close and `join()` never returns.
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/o/r/issues/5/comments"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/o/r/issues/5/comments"))
        .respond_with(
            ResponseTemplate::new(201).set_body_json(json!({"id": 9, "body": "", "html_url": ""})),
        )
        .mount(&server)
        .await;
    Mock::given(method("PATCH"))
        .and(path("/repos/o/r/issues/comments/9"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id": 9})))
        .expect(1..)
        .mount(&server)
        .await;

    let mut report = RunReport::new(
        chrono_tz::UTC,
        MARKER,
        Command::Plan,
        "u",
        ShowEmptyPlans::Table,
        "nikama",
    );
    report.row_mut("p");
    let (writer, task) = ReportWriter::start(github(&server), 5, report, CommentMode::Single);
    let held_clone = writer.clone();
    writer.update(|r| r.row_mut("p").status = RowStatus::NoChanges);
    writer.finish().await;
    tokio::time::timeout(std::time::Duration::from_secs(5), task.join())
        .await
        .expect("writer task must stop after finish() even while clones are alive");
    // Updates after finish are dropped silently rather than panicking.
    held_clone.update(|r| r.row_mut("p").status = RowStatus::Changes);
    held_clone.flush().await;

    let reqs = server.received_requests().await.unwrap();
    let patches: Vec<_> = reqs.iter().filter(|r| r.method == "PATCH").collect();
    let last: serde_json::Value = serde_json::from_slice(&patches.last().unwrap().body).unwrap();
    let body = last["body"].as_str().unwrap();
    assert!(body.contains("| p |"));
    assert!(!body.contains("· running"));
}

#[tokio::test]
async fn writer_per_project_mode_creates_one_comment_per_project() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/o/r/issues/5/comments"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/o/r/issues/5/comments"))
        .respond_with(
            ResponseTemplate::new(201).set_body_json(json!({"id": 1, "body": "", "html_url": ""})),
        )
        .expect(2)
        .mount(&server)
        .await;
    Mock::given(method("PATCH"))
        .and(path_regex("/repos/o/r/issues/comments/.*"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&server)
        .await;
    let mut report = RunReport::new(
        chrono_tz::UTC,
        MARKER,
        Command::Plan,
        "u",
        ShowEmptyPlans::Table,
        "nikama",
    );
    report.row_mut("a");
    report.row_mut("b");
    let (writer, task) = ReportWriter::start(github(&server), 5, report, CommentMode::PerProject);
    writer.finish().await;
    drop(writer);
    task.join().await;
}

fn drift_target<'a>(project: &'a str, run_url: Option<&'a str>) -> DriftTarget<'a> {
    DriftTarget {
        project,
        dir: "infra/prod/network",
        workspace: "default",
        repo: "o/r",
        run_url,
        now: chrono::DateTime::parse_from_rfc3339("2026-11-29T00:05:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc),
        timezone: chrono_tz::UTC,
    }
}

fn drift_summary() -> PlanSummary {
    PlanSummary {
        create: 1,
        update: 2,
        replace: 1,
        rows: vec![
            (
                "aws_security_group_rule.allow_https".into(),
                "create".into(),
            ),
            ("aws_instance.bastion".into(), "update".into()),
            ("aws_route_table.private".into(), "update".into()),
            ("aws_db_parameter_group.main".into(), "replace".into()),
        ],
        ..Default::default()
    }
}

async fn slack_requests(server: &MockServer) -> Vec<String> {
    server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|r| {
            let v: serde_json::Value = serde_json::from_slice(&r.body).unwrap();
            v["text"].as_str().unwrap().to_string()
        })
        .collect()
}

#[tokio::test]
async fn slack_notifier_sends_one_summary_message_with_a_plan_excerpt() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/hook"))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;
    let plan = (0..1000)
        .map(|i| format!("  ~ attr_{:04} = \"a\" -> \"b\"", i))
        .collect::<Vec<_>>()
        .join("\n");
    let prefix = "<@U012AB3CD> Please check the drift.";
    SlackWebhook::new(&format!("{}/hook", server.uri()), Some(prefix))
        .with_wakeup_word("nikama")
        .notify(
            &drift_target("proj", Some("https://gh/o/r/actions/runs/7")),
            &drift_summary(),
            &plan,
        )
        .await
        .unwrap();
    let texts = slack_requests(&server).await;
    assert_eq!(texts.len(), 1);
    let text = &texts[0];
    assert!(text.starts_with(&format!(
        "{prefix}\n:warning: *Drift detected:* `proj`  (+1 ~2 -0 ±1)\n*Repository:* o/r  ·  *Directory:* `infra/prod/network`  ·  *Workspace:* default\n\n➕ `aws_security_group_rule.allow_https`\n🔄 `aws_instance.bastion`\n"
    )));
    assert!(text.contains("♻️ `aws_db_parameter_group.main`\n"));
    // The excerpt is escaped for mrkdwn and cut, pointing at the run.
    assert!(text.contains("attr_0000 = \"a\" -&gt; \"b\""));
    assert!(text.contains("\n... (truncated)\n```\n"));
    assert!(text.ends_with(
        "Full plan: <https://gh/o/r/actions/runs/7|Workflow run>  ·  Fix: comment `nikama apply -p proj` on a PR touching this project"
    ));
    assert!(text.chars().count() < 3_500);
}

#[tokio::test]
async fn slack_notifier_caps_the_resource_list_and_links_short_plans() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;
    let mut summary = drift_summary();
    summary.rows = (0..25)
        .map(|i| (format!("aws_s3_bucket.b{i}"), "create".to_string()))
        .collect();
    summary.output_changes = 2;
    SlackWebhook::new(&server.uri(), None)
        .notify(
            &drift_target("proj", Some("https://gh/o/r/actions/runs/7")),
            &summary,
            "  + resource \"aws_s3_bucket\" \"b0\" {}",
        )
        .await
        .unwrap();
    let text = slack_requests(&server).await.remove(0);
    assert!(text.starts_with(":warning: *Drift detected:* `proj`"));
    assert!(text.contains("➕ `aws_s3_bucket.b19`\n… and 5 more\n_outputs_: 2 changed\n"));
    assert!(!text.contains("aws_s3_bucket.b20"));
    assert!(!text.contains("truncated"));
    assert!(text.contains(
        "```\n<https://gh/o/r/actions/runs/7|Workflow run>  ·  Fix: comment `digger apply -p proj`"
    ));
}

#[tokio::test]
async fn slack_notifier_full_plan_mode_splits_the_plan_after_the_summary() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200))
        .expect(4)
        .mount(&server)
        .await;
    let plan = (0..1000)
        .map(|i| format!("line {:04}", i))
        .collect::<Vec<_>>()
        .join("\n");
    let prefix = "<@U012AB3CD> Please check the drift.";
    SlackWebhook::new(&server.uri(), Some(prefix))
        .with_full_plan(true)
        .notify(&drift_target("proj", None), &drift_summary(), &plan)
        .await
        .unwrap();
    let texts = slack_requests(&server).await;
    assert_eq!(texts.len(), 4);
    assert!(texts[0].starts_with(&format!("{prefix}\n:warning: *Drift detected:* `proj`")));
    assert!(!texts[0].contains("line 0000"));
    assert!(
        texts[0].ends_with("Fix: comment `digger apply -p proj` on a PR touching this project")
    );
    assert!(texts[1].starts_with("*Project:* `proj` (plan 1/3)\n```\nline 0000\n"));
    assert!(texts[3].starts_with("*Project:* `proj` (plan 3/3)\n"));
    assert!(texts[3].ends_with("line 0999\n```"));
    for continuation in &texts[1..] {
        assert!(!continuation.contains(prefix));
    }
}

#[tokio::test]
async fn slack_notifier_prepends_prefix_to_error_notifications() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(body_json(json!({
            "text": "<!subteam^SAZ94GDB8> Please check the run.\n:x: *Drift check failed:* `p`\n*Repository:* o/r  ·  *Directory:* `infra/prod/network`  ·  *Workspace:* default\n*Error:* plan failed: exit code 1\n```\nplan failed: exit code 1\n\n--- stderr ---\nError: no &lt;credentials&gt;\n```\n<https://gh/o/r/actions/runs/7|Workflow run>"
        })))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;
    SlackWebhook::new(
        &server.uri(),
        Some("<!subteam^SAZ94GDB8> Please check the run."),
    )
    .notify_error(
        &drift_target("p", Some("https://gh/o/r/actions/runs/7")),
        "plan failed: exit code 1\n\n--- stderr ---\nError: no <credentials>\n",
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn slack_notifier_keeps_the_tail_of_long_errors() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;
    let error = (0..500)
        .map(|i| format!("line {:04}", i))
        .collect::<Vec<_>>()
        .join("\n");
    SlackWebhook::new(&server.uri(), None)
        .notify_error(&drift_target("p", None), &error)
        .await
        .unwrap();
    let text = slack_requests(&server).await.remove(0);
    assert!(text.contains("*Error:* line 0000\n```\n...\nline "));
    assert!(!text.contains("```\nline 0000"));
    assert!(text.ends_with("line 0499\n```\n"));
}

#[tokio::test]
async fn slack_notifier_run_summary_is_sent_only_when_something_happened() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(body_json(json!({
            "text": ":bar_chart: *Drift check summary:* o/r  —  12 projects checked\n:warning: 2 drifted: `prod-network` (+1 ~2 -0 ±1), `prod-db` (+0 ~1 -0 ±0)\n:x: 1 failed: `staging-eks`\n:white_check_mark: 9 clean\n<https://gh/o/r/actions/runs/7|Workflow run>"
        })))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;
    let slack = SlackWebhook::new(&server.uri(), Some("<@U012AB3CD> hi"));
    slack
        .notify_run(&DriftRunSummary {
            repo: "o/r",
            run_url: Some("https://gh/o/r/actions/runs/7"),
            checked: 12,
            drifted: vec![
                ("prod-network".into(), "+1 ~2 -0 ±1".into()),
                ("prod-db".into(), "+0 ~1 -0 ±0".into()),
            ],
            failed: vec!["staging-eks".into()],
        })
        .await
        .unwrap();
    slack
        .notify_run(&DriftRunSummary {
            repo: "o/r",
            run_url: None,
            checked: 12,
            drifted: vec![],
            failed: vec![],
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn slack_notifier_reports_http_errors() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&server)
        .await;
    let err = SlackWebhook::new(&server.uri(), None)
        .notify_error(&drift_target("p", None), "boom")
        .await
        .unwrap_err();
    assert!(err.to_string().contains("500"));
}

#[tokio::test]
async fn issue_notifier_creates_or_updates() {
    assert_issue_notifier_creates_or_updates("", &["digger"]).await;
    assert_issue_notifier_creates_or_updates(" , ", &["digger"]).await;
    assert_issue_notifier_creates_or_updates("terraform drift", &["terraform drift"]).await;
    assert_issue_notifier_creates_or_updates(" terraform drift, , 🚨 ", &["terraform drift", "🚨"])
        .await;
}

async fn assert_issue_notifier_creates_or_updates(label_input: &str, labels: &[&str]) {
    let server = MockServer::start().await;
    let existing_body = "old body\n\n<!-- nikama-drift: project=existing first-detected=2026-11-27T00:04:12Z changes=\"+1 ~2 -0 ±1\" -->\n";
    Mock::given(method("GET"))
        .and(path("/repos/o/r/issues"))
        .and(query_param("state", "open"))
        .and(query_param("labels", labels.join(",")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"number": 3, "title": "Drift detected in project: existing", "html_url": "", "body": existing_body}
        ])))
        .expect(2)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/o/r/issues"))
        .and(body_partial_json(
            json!({"title": "Drift detected in project: fresh", "labels": labels}),
        ))
        .respond_with(
            ResponseTemplate::new(201)
                .set_body_json(json!({"number": 4, "title": "t", "html_url": ""})),
        )
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PATCH"))
        .and(path("/repos/o/r/issues/3"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .expect(1)
        .mount(&server)
        .await;
    let n = GithubIssueNotifier::new(github(&server), "nikama", label_input);
    let run = Some("https://gh/o/r/actions/runs/7");
    n.notify(&drift_target("fresh", run), &drift_summary(), "plan")
        .await
        .unwrap();
    n.notify(&drift_target("existing", run), &drift_summary(), "plan")
        .await
        .unwrap();

    let reqs = server.received_requests().await.unwrap();
    let created = reqs
        .iter()
        .find(|r| r.method == "POST" && r.url.path() == "/repos/o/r/issues")
        .unwrap();
    let body = serde_json::from_slice::<serde_json::Value>(&created.body).unwrap()["body"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(body.starts_with(
        "## :warning: Drift detected in `fresh`\n\n| | |\n|---|---|\n| Repository | `o/r` |\n| Directory | `infra/prod/network` |\n| Workspace | `default` |\n| Changes | `+1 ~2 -0 ±1` (4 resources) |\n| Last detected | 2026-11-29 00:05 UTC · [workflow run](https://gh/o/r/actions/runs/7) |\n| First detected | 2026-11-29 00:05 UTC |\n\n### Plan summary\n\n| Resource | Action |\n|---|---|\n| `aws_security_group_rule.allow_https` | ➕ create |\n"
    ));
    assert!(body.contains(
        "\n<details><summary><b>fresh</b> · plan output (+1 ~2 -0 ±1)</summary>\n\n```terraform\nplan\n```\n</details>\n\n### How to fix\n\n- **Apply the code**: open a pull request that touches `infra/prod/network` and comment `nikama apply -p fresh` on it.\n"
    ));
    assert!(body.ends_with(
        "<!-- nikama-drift: project=fresh first-detected=2026-11-29T00:05:00Z changes=\"+1 ~2 -0 ±1\" -->\n"
    ));

    // The existing issue keeps its first detection time; the changes did
    // not differ, so no comment is added.
    let updated = reqs.iter().find(|r| r.method == "PATCH").unwrap();
    let body = serde_json::from_slice::<serde_json::Value>(&updated.body).unwrap()["body"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(body.contains("| Last detected | 2026-11-29 00:05 UTC · [workflow run](https://gh/o/r/actions/runs/7) |\n| First detected | 2026-11-27 00:04 UTC |\n"));
    assert!(body.ends_with(
        "<!-- nikama-drift: project=existing first-detected=2026-11-27T00:04:12Z changes=\"+1 ~2 -0 ±1\" -->\n"
    ));
    assert!(!reqs.iter().any(|r| r.url.path().ends_with("/comments")));
}

#[tokio::test]
async fn issue_notifier_comments_when_the_changes_differ() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/o/r/issues"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"number": 3, "title": "Drift detected in project: p", "html_url": "",
             "body": "x\n<!-- nikama-drift: project=p first-detected=2026-11-27T00:04:12Z changes=\"+1 ~1 -0 ±0\" -->\n"}
        ])))
        .mount(&server)
        .await;
    Mock::given(method("PATCH"))
        .and(path("/repos/o/r/issues/3"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/o/r/issues/3/comments"))
        .and(body_json(json!({
            "body": "Drift changed on 2026-11-29 00:05 UTC: `+1 ~1 -0 ±0` → `+1 ~2 -0 ±1` ([workflow run](https://gh/o/r/actions/runs/7))"
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({"id": 1, "body": "", "html_url": ""})))
        .expect(1)
        .mount(&server)
        .await;
    GithubIssueNotifier::new(github(&server), "nikama", "")
        .notify(
            &drift_target("p", Some("https://gh/o/r/actions/runs/7")),
            &drift_summary(),
            "plan",
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn issue_notifier_opens_an_issue_for_failed_checks_unless_disabled() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/o/r/issues"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/o/r/issues"))
        .and(body_partial_json(json!({
            "title": "Drift check failed in project: p",
            "labels": ["digger"],
        })))
        .respond_with(
            ResponseTemplate::new(201)
                .set_body_json(json!({"number": 9, "title": "t", "html_url": ""})),
        )
        .expect(1)
        .mount(&server)
        .await;
    let target = drift_target("p", Some("https://gh/o/r/actions/runs/7"));
    let error = "plan failed: exit code 1\n\n--- stderr ---\nError: a | b\n";
    GithubIssueNotifier::new(github(&server), "nikama", "")
        .notify_error(&target, error)
        .await
        .unwrap();
    let created = server
        .received_requests()
        .await
        .unwrap()
        .into_iter()
        .find(|r| r.method == "POST")
        .unwrap();
    let body = serde_json::from_slice::<serde_json::Value>(&created.body).unwrap()["body"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(body.starts_with(
        "## :x: Drift check failed in `p`\n\n| | |\n|---|---|\n| Repository | `o/r` |\n| Directory | `infra/prod/network` |\n| Workspace | `default` |\n| Error | plan failed: exit code 1 |\n| Last failed | 2026-11-29 00:05 UTC · [workflow run](https://gh/o/r/actions/runs/7) |\n\n<details><summary><b>p</b> · error</summary>\n\n```\nplan failed: exit code 1\n\n--- stderr ---\nError: a | b\n```\n</details>\n"
    ));
    assert!(body.ends_with("<!-- nikama-drift-error: project=p -->\n"));

    // Disabled: nothing is sent.
    GithubIssueNotifier::new(github(&server), "nikama", "")
        .with_issues_on_error(false)
        .notify_error(&target, error)
        .await
        .unwrap();
    assert_eq!(server.received_requests().await.unwrap().len(), 2);
}

#[tokio::test]
async fn writer_hides_only_fully_superseded_plans_after_publication() {
    // Exercise the real REST publication and GraphQL mutation together.
    for scenario in [
        "success",
        "partial",
        "failed-plan",
        "failed-publish",
        "other-author",
        "newer-comment",
        "apply",
        "latest",
        "graphql-error",
        "per-project",
        "running",
        "legacy",
    ] {
        let server = MockServer::start().await;
        let mut old = RunReport::new(
            chrono_tz::UTC,
            "<!-- nikama:run=10:attempt=1 -->",
            Command::Plan,
            "https://gh/o/r/actions/runs/10",
            ShowEmptyPlans::Hide,
            "nikama",
        );
        old.row_mut("p").status = RowStatus::Changes;
        old.row_mut("q").status = RowStatus::NoChanges;
        old.finished = scenario != "running";
        if scenario == "apply" {
            old.command = Command::Apply;
        }
        let mut body = if scenario == "per-project" {
            old.render_per_project().remove(0).1
        } else {
            old.render().remove(0)
        };
        if scenario == "legacy" {
            body = body
                .lines()
                .filter(|line| !line.starts_with("<!-- nikama:scope "))
                .collect::<Vec<_>>()
                .join("\n");
        }
        Mock::given(method("GET")).and(path("/repos/o/r/issues/5/comments"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                {"id": if scenario == "newer-comment" { 99 } else { 10 },
                 "node_id": "old-plan", "user": {"id": if scenario == "other-author" { 2 } else { 1 }},
                 "body": body},
                {"id": 9, "node_id": "human", "user": {"id": 1}, "body": "human comment"}
            ]))).mount(&server).await;
        Mock::given(method("POST"))
            .and(path("/repos/o/r/issues/5/comments"))
            .respond_with(if scenario == "failed-publish" {
                ResponseTemplate::new(403).set_body_json(json!({"message": "forbidden"}))
            } else {
                ResponseTemplate::new(201).set_body_json(json!({"id": 55, "user": {"id": 1}}))
            })
            .mount(&server)
            .await;
        Mock::given(method("PATCH"))
            .and(path("/repos/o/r/issues/comments/55"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id": 55})))
            .mount(&server)
            .await;
        let hide = matches!(scenario, "success" | "graphql-error" | "per-project");
        Mock::given(method("POST")).and(path("/graphql"))
            .and(body_partial_json(json!({"variables": {"id": "old-plan"}})))
            .respond_with(ResponseTemplate::new(200).set_body_json(if scenario == "graphql-error" {
                json!({"errors": [{"message": "forbidden"}]})
            } else {
                json!({"data": {"minimizeComment": {"minimizedComment": {"isMinimized": true}}}})
            })).expect(if hide {1} else {0}).mount(&server).await;
        let mut current = RunReport::new(
            chrono_tz::UTC,
            MARKER,
            Command::Plan,
            "u",
            ShowEmptyPlans::Hide,
            "nikama",
        );
        current.row_mut("p");
        if !matches!(scenario, "partial" | "per-project") {
            current.row_mut("q");
        }
        let mode = match scenario {
            "latest" => CommentMode::Latest,
            // A single project per comment lets p be replaced independently.
            "per-project" => CommentMode::PerProject,
            _ => CommentMode::Single,
        };
        let (writer, task) = ReportWriter::start(github(&server), 5, current, mode);
        writer.flush().await;
        assert!(
            !server
                .received_requests()
                .await
                .unwrap()
                .iter()
                .any(|r| r.url.path() == "/graphql")
        );
        writer.update(move |r| {
            r.row_mut("p").status = if scenario == "failed-plan" {
                RowStatus::Failed
            } else {
                RowStatus::Changes
            };
            if !matches!(scenario, "partial" | "per-project") {
                r.row_mut("q").status = RowStatus::NoChanges;
            }
        });
        writer.finish().await;
        task.join().await;
        let requests = server.received_requests().await.unwrap();
        if hide {
            let index = requests
                .iter()
                .position(|r| r.url.path() == "/graphql")
                .unwrap();
            let mutation: serde_json::Value =
                serde_json::from_slice(&requests[index].body).unwrap();
            assert!(
                mutation["query"]
                    .as_str()
                    .unwrap()
                    .contains("classifier: OUTDATED")
            );
            assert!(requests[..index].iter().any(|r| r.method == "PATCH"));
        }
        server.verify().await;
    }
}
