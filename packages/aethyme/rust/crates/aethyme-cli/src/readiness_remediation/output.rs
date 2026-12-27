//! Plan rendering and usage text.

use super::*;

pub(super) fn render_plan(report: &ReadinessRemediationPlan, json: bool) -> Result<(), String> {
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(report).map_err(|error| error.to_string())?
        );
        return Ok(());
    }
    println!("Readiness remediation plan: {}", report.plan_sha256);
    println!("Source HEAD: {}", report.source_head);
    println!("Repository mode: {:?}", report.repository_mode);
    println!(
        "Repository schema: {} -> {}",
        report.repository_schema, report.target_schema
    );
    println!("Managed state: {}", report.managed_state_digest);
    println!("Safe to apply: {}", report.safe);
    println!("Applied: {}", report.applied);
    for change in &report.changes {
        println!(
            "  {:?}: {} {}@{} -> {}@{} ({:?})",
            change.action,
            change.path,
            optional(&change.before_sha256),
            optional(&change.before_mode),
            optional(&change.after_sha256),
            optional(&change.after_mode),
            change.ownership,
        );
    }
    for action in &report.actions {
        println!(
            "  action: {} — {}{}",
            action.id,
            action.summary,
            if action.review_required {
                " [review required]"
            } else {
                ""
            }
        );
    }
    for path in &report.dirty_overlapping_paths {
        println!("  overlapping dirty path: {path}");
    }
    for path in &report.dirty_disjoint_paths {
        println!("  disjoint dirty path: {path}");
    }
    for blocker in &report.blockers {
        println!("  blocker: {blocker}");
    }
    for warning in &report.warnings {
        println!("  warning: {warning}");
    }
    println!("Next: {}", report.next_action);
    Ok(())
}

fn optional(value: &Option<String>) -> &str {
    value.as_deref().unwrap_or("absent")
}

pub(super) fn print_usage() {
    println!("Usage:");
    println!(
        "  aethyme broker status readiness plan [--repo <path>] [--local-only] [--resolution-file <path>] [--diff|--json]"
    );
    println!(
        "  aethyme broker status readiness apply [--repo <path>] [--local-only] [--resolution-file <path>] --confirm <plan-sha256> [--json]"
    );
    println!(
        "  aethyme broker status readiness recover [--repo <path>] --plan <plan-sha256> [--json]"
    );
}
