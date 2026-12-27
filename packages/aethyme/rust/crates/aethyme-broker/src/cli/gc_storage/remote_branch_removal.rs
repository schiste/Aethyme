//! The `gc remote-branches` command.

use super::*;

/// `gc remote-branches plan`: preview the remote session-branch cleanup.
pub(super) fn run_gc_remote_branches(parsed: Parsed) -> Result<(), UsageError> {
    if parsed.positional.len() != 2 || parsed.positional[1] != "plan" {
        return Err(UsageError::Message(
            "gc remote-branches accepts `plan [--limit <n>] [--json]`; deletion runs only in the \
             background worker (`aethyme broker gc sweep`) when `[remote_branches] \
             delete_merged = true`"
                .into(),
        ));
    }
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    let limit = parsed.limit.map(|limit| limit as usize);
    let report = broker.plan_remote_branch_cleanup(limit);
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        render_remote_branch_cleanup(&report);
    }
    Ok(())
}

pub(super) fn render_remote_branch_cleanup(
    report: &crate::remote_branch_cleanup::RemoteBranchCleanupReport,
) {
    out!(
        "Remote session branches ({}): {} awaiting a decision; deletion {}.",
        report.repository.as_deref().unwrap_or("unknown repository"),
        report.backlog,
        if report.enabled {
            "enabled"
        } else {
            "disabled"
        }
    );
    if let Some(skipped) = &report.skipped {
        out!("  skipped: {skipped}");
    }
    for item in &report.items {
        let pr = item
            .pr_number
            .map(|number| format!(" (#{number})"))
            .unwrap_or_default();
        out!("  {} {}{pr}: {}", item.outcome, item.branch, item.reason);
        for retarget in &item.retargets {
            out!(
                "    retarget #{} to {}: {}",
                retarget.pull_request,
                retarget.to,
                retarget.outcome
            );
        }
    }
    if let Some(stopped) = &report.stopped {
        out!("  stopped: {stopped}");
    }
    if let Some(next) = &report.next_action {
        out!("  next: {next}");
    }
}
