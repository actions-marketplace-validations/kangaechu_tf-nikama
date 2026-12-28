//! Interpretation of `terraform show -json` plans and apply output.

use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlanSummary {
    pub create: u32,
    pub update: u32,
    pub delete: u32,
    pub replace: u32,
    /// Resources brought under management by `import` blocks. An import may
    /// also carry an update, which is counted in `update` as well.
    pub import: u32,
    /// Resources removed from state without destroying the remote object.
    pub forget: u32,
    /// Resources renamed in state by `moved` blocks. A move may also carry
    /// an update, which is counted in `update` as well.
    pub moved: u32,
    pub output_changes: u32,
    /// Per-resource rows: (address, action label).
    pub rows: Vec<(String, String)>,
}

impl PlanSummary {
    /// Whether there are any planned actions.
    pub fn is_empty(&self) -> bool {
        self.create == 0
            && self.update == 0
            && self.delete == 0
            && self.replace == 0
            && self.import == 0
            && self.forget == 0
            && self.moved == 0
            && self.output_changes == 0
    }

    /// Whether applying the plan touches real objects. Imports, moves, state
    /// removals and output changes only rewrite the state.
    pub fn affects_resources(&self) -> bool {
        self.create > 0 || self.update > 0 || self.delete > 0 || self.replace > 0
    }
    pub fn short(&self) -> String {
        let mut s = format!(
            "+{} ~{} -{} ±{}",
            self.create, self.update, self.delete, self.replace
        );
        if self.import > 0 {
            s.push_str(&format!(" ↓{}", self.import));
        }
        if self.forget > 0 {
            s.push_str(&format!(" forget {}", self.forget));
        }
        if self.moved > 0 {
            s.push_str(&format!(" moved {}", self.moved));
        }
        s
    }
}

/// `(imported, added, changed, destroyed)` parsed from apply or destroy output.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ApplySummary {
    pub imported: u32,
    pub added: u32,
    pub changed: u32,
    pub destroyed: u32,
}

#[derive(Debug, Deserialize)]
struct TfPlan {
    #[serde(default)]
    resource_changes: Vec<ResourceChange>,
    #[serde(default)]
    output_changes: BTreeMap<String, Change>,
}

#[derive(Debug, Deserialize)]
struct ResourceChange {
    address: String,
    /// Present when the resource was renamed by a `moved` block.
    #[serde(default)]
    previous_address: Option<String>,
    change: Change,
}

#[derive(Debug, Deserialize)]
struct Change {
    #[serde(default)]
    actions: Vec<String>,
    /// Present when the resource is being imported (`import` block).
    #[serde(default)]
    importing: Option<Value>,
}

fn classify(actions: &[String]) -> Option<&'static str> {
    let a: Vec<&str> = actions.iter().map(|s| s.as_str()).collect();
    match a.as_slice() {
        [] | ["no-op"] => None,
        ["read"] => None,
        ["create"] => Some("create"),
        ["update"] => Some("update"),
        ["delete"] => Some("delete"),
        ["delete", "create"] | ["create", "delete"] => Some("replace"),
        ["forget"] => Some("forget"),
        ["forget", "create"] | ["create", "forget"] => Some("forget+create"),
        _ => Some("update"),
    }
}

/// Parse a plan JSON document into a summary.
pub fn plan_summary_from_json(json: &str) -> Result<PlanSummary, serde_json::Error> {
    let plan: TfPlan = serde_json::from_str(json)?;
    let mut s = PlanSummary::default();
    for rc in &plan.resource_changes {
        let kind = classify(&rc.change.actions);
        if let Some(kind) = kind {
            match kind {
                "create" => s.create += 1,
                "update" => s.update += 1,
                "delete" => s.delete += 1,
                "replace" => s.replace += 1,
                "forget" => s.forget += 1,
                "forget+create" => {
                    s.forget += 1;
                    s.create += 1;
                }
                _ => {}
            }
        }
        let importing = rc.change.importing.is_some();
        if importing {
            s.import += 1;
        }
        let moved_from = rc
            .previous_address
            .as_deref()
            .filter(|prev| *prev != rc.address);
        if moved_from.is_some() {
            s.moved += 1;
        }
        let mut parts: Vec<&str> = Vec::new();
        if importing {
            parts.push("import");
        }
        if moved_from.is_some() {
            parts.push("moved");
        }
        parts.extend(kind);
        if parts.is_empty() {
            continue;
        }
        let address = match moved_from {
            Some(prev) => format!("{} → {}", prev, rc.address),
            None => rc.address.clone(),
        };
        s.rows.push((address, parts.join("+")));
    }
    for c in plan.output_changes.values() {
        if classify(&c.actions).is_some() {
            s.output_changes += 1;
        }
    }
    Ok(s)
}

/// Make a resource address safe inside a Markdown table cell: `|` splits
/// cells even inside backticks, so it is escaped; line breaks end the row.
fn escape_table_cell(s: &str) -> String {
    s.replace('|', "\\|").replace(['\r', '\n'], " ")
}

/// Markdown table of the resource changes.
pub fn plan_summary_table(summary: &PlanSummary) -> String {
    if summary.rows.is_empty() {
        return String::new();
    }
    let mut out = String::from("| Resource | Action |\n|---|---|\n");
    for (addr, action) in &summary.rows {
        let sym: Vec<&str> = action
            .split('+')
            .map(|a| match a {
                "create" => "➕ create",
                "update" => "🔄 update",
                "delete" => "❌ delete",
                "replace" => "♻️ replace",
                "import" => "📥 import",
                "forget" => "forget (remove from state)",
                "moved" => "📦 moved",
                other => other,
            })
            .collect();
        out.push_str(&format!(
            "| `{}` | {} |\n",
            escape_table_cell(addr),
            sym.join(", ")
        ));
    }
    if summary.output_changes > 0 {
        out.push_str(&format!(
            "| _outputs_ | {} changed |\n",
            summary.output_changes
        ));
    }
    out
}

/// Summary parsed from apply or destroy output; the last match wins. Handles
/// `Resources: 1 added, 2 changed, 3 destroyed`, the import form
/// `Resources: 4 imported, 1 added, 2 changed, 3 destroyed` and the destroy
/// form `Resources: 3 destroyed`.
pub fn apply_summary_from_output(output: &str) -> Option<ApplySummary> {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| {
        regex::Regex::new(
            r"Resources: (?:(\d+) imported, )?(?:(\d+) added, (\d+) changed, )?(\d+) destroyed",
        )
        .unwrap()
    });
    let mut last = None;
    for cap in re.captures_iter(output) {
        let num = |i: usize| {
            cap.get(i)
                .and_then(|m| m.as_str().parse().ok())
                .unwrap_or(0)
        };
        last = Some(ApplySummary {
            imported: num(1),
            added: num(2),
            changed: num(3),
            destroyed: num(4),
        });
    }
    last
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summarizes_plan() {
        let json = r#"{
          "resource_changes": [
            {"address": "aws_s3_bucket.a", "change": {"actions": ["create"]}},
            {"address": "aws_s3_bucket.b", "change": {"actions": ["no-op"]}},
            {"address": "aws_instance.c", "change": {"actions": ["delete", "create"]}},
            {"address": "aws_instance.d", "change": {"actions": ["update"]}},
            {"address": "aws_instance.e", "change": {"actions": ["delete"]}}
          ],
          "output_changes": {"x": {"actions": ["update"]}, "y": {"actions": ["no-op"]}}
        }"#;
        let s = plan_summary_from_json(json).unwrap();
        assert_eq!(
            (s.create, s.update, s.delete, s.replace, s.output_changes),
            (1, 1, 1, 1, 1)
        );
        assert!(!s.is_empty());
        assert!(plan_summary_table(&s).contains("aws_instance.c"));
    }

    #[test]
    fn table_escapes_pipes_in_addresses() {
        let json = r#"{
          "resource_changes": [
            {"address": "module.x[\"a|b\"].aws_s3_bucket.this", "change": {"actions": ["create"]}},
            {"address": "module.y[\"with space\"].aws_s3_bucket.this", "change": {"actions": ["update"]}}
          ]
        }"#;
        let s = plan_summary_from_json(json).unwrap();
        let table = plan_summary_table(&s);
        assert!(
            table.contains("| `module.x[\"a\\|b\"].aws_s3_bucket.this` | ➕ create |\n"),
            "{}",
            table
        );
        assert!(table.contains("| `module.y[\"with space\"].aws_s3_bucket.this` | 🔄 update |\n"));
        // Header, separator and exactly two data rows: nothing split.
        assert_eq!(table.lines().count(), 4);
        assert!(table.lines().skip(2).all(|l| l.matches(" | ").count() == 1));
    }

    #[test]
    fn counts_imports() {
        let json = r#"{
          "resource_changes": [
            {"address": "aws_iam_role.a", "change": {"actions": ["no-op"], "importing": {"id": "a"}}},
            {"address": "aws_iam_role.b", "change": {"actions": ["update"], "importing": {"id": "b"}}},
            {"address": "aws_iam_role.c", "change": {"actions": ["no-op"]}}
          ]
        }"#;
        let s = plan_summary_from_json(json).unwrap();
        assert_eq!((s.import, s.update, s.create), (2, 1, 0));
        assert!(!s.is_empty());
        assert_eq!(s.short(), "+0 ~1 -0 ±0 ↓2");
        let table = plan_summary_table(&s);
        assert!(table.contains("| `aws_iam_role.a` | 📥 import |"));
        assert!(table.contains("| `aws_iam_role.b` | 📥 import, 🔄 update |"));
        assert!(!table.contains("aws_iam_role.c"));
    }

    #[test]
    fn counts_state_removals_without_counting_updates_or_deletions() {
        let s = plan_summary_from_json(
            r#"{"resource_changes": [{"address":"github_repository.docs","change":{"actions":["forget"]}}]}"#,
        )
        .unwrap();

        assert_eq!(s.short(), "+0 ~0 -0 ±0 forget 1");
        assert!(!s.is_empty());
        assert!(
            plan_summary_table(&s)
                .contains("| `github_repository.docs` | forget (remove from state) |")
        );

        for actions in [r#"["forget","create"]"#, r#"["create","forget"]"#] {
            let json = format!(
                r#"{{"resource_changes": [{{"address":"example","change":{{"actions":{actions}}}}}]}}"#
            );
            let s = plan_summary_from_json(&json).unwrap();
            assert_eq!(s.short(), "+1 ~0 -0 ±0 forget 1");
        }
    }

    #[test]
    fn counts_moves_as_state_only_changes() {
        let json = r#"{
          "resource_changes": [
            {"address": "aws_s3_bucket.new", "previous_address": "aws_s3_bucket.old", "change": {"actions": ["no-op"]}},
            {"address": "aws_s3_bucket.same", "previous_address": "aws_s3_bucket.same", "change": {"actions": ["no-op"]}},
            {"address": "module.b.aws_instance.x", "previous_address": "module.a.aws_instance.x", "change": {"actions": ["update"]}}
          ]
        }"#;
        let s = plan_summary_from_json(json).unwrap();
        assert_eq!((s.moved, s.update), (2, 1));
        assert!(!s.is_empty());
        assert!(s.affects_resources());
        assert_eq!(s.short(), "+0 ~1 -0 ±0 moved 2");
        let table = plan_summary_table(&s);
        assert!(table.contains("| `aws_s3_bucket.old → aws_s3_bucket.new` | 📦 moved |"));
        assert!(table.contains(
            "| `module.a.aws_instance.x → module.b.aws_instance.x` | 📦 moved, 🔄 update |"
        ));
        assert!(!table.contains("aws_s3_bucket.same"));

        let only_moves = plan_summary_from_json(
            r#"{"resource_changes": [{"address": "b", "previous_address": "a", "change": {"actions": ["no-op"]}}]}"#,
        )
        .unwrap();
        assert!(!only_moves.is_empty());
        assert!(!only_moves.affects_resources());
    }

    #[test]
    fn state_only_plans_do_not_affect_resources() {
        let json = r#"{
          "resource_changes": [
            {"address": "aws_iam_role.a", "change": {"actions": ["no-op"], "importing": {"id": "a"}}},
            {"address": "github_repository.docs", "change": {"actions": ["forget"]}}
          ],
          "output_changes": {"x": {"actions": ["update"]}}
        }"#;
        let s = plan_summary_from_json(json).unwrap();
        assert!(!s.is_empty());
        assert!(!s.affects_resources());
        let with_update = plan_summary_from_json(
            r#"{"resource_changes": [{"address": "aws_iam_role.b", "change": {"actions": ["update"], "importing": {"id": "b"}}}]}"#,
        )
        .unwrap();
        assert!(with_update.affects_resources());
    }

    #[test]
    fn empty_plan() {
        let s = plan_summary_from_json(
            r#"{"resource_changes": [{"address":"a","change":{"actions":["no-op"]}}]}"#,
        )
        .unwrap();
        assert!(s.is_empty());
    }

    #[test]
    fn apply_summary() {
        assert_eq!(
            apply_summary_from_output(
                "Apply complete! Resources: 1 added, 2 changed, 3 destroyed."
            ),
            Some(ApplySummary {
                imported: 0,
                added: 1,
                changed: 2,
                destroyed: 3
            })
        );
        assert_eq!(apply_summary_from_output("nothing"), None);
        assert_eq!(
            apply_summary_from_output("Destroy complete! Resources: 4 destroyed."),
            Some(ApplySummary {
                destroyed: 4,
                ..Default::default()
            })
        );
        assert_eq!(
            apply_summary_from_output(
                "Apply complete! Resources: 67 imported, 0 added, 0 changed, 0 destroyed."
            ),
            Some(ApplySummary {
                imported: 67,
                ..Default::default()
            })
        );
    }
}
