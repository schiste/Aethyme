//! Advice and retarget targets.

use super::*;

impl Broker {
    /// Repository status advice: the backlog, and what to run about it.
    /// `None` when there is no backlog.
    pub(crate) fn remote_branch_cleanup_advice(&self) -> Option<serde_json::Value> {
        let backlog = self.store_ref().remote_branch_cleanup_backlog().ok()?;
        if backlog == 0 {
            return None;
        }
        let enabled = self
            .remote_branch_policy()
            .map(|(policy, _)| policy.delete_merged)
            .unwrap_or(false);
        let next_action = if enabled {
            "the background worker (`aethyme broker gc sweep`) deletes merged ones in bounded \
             batches; preview with `aethyme broker gc remote-branches plan --json`"
        } else {
            "preview what would be deleted with `aethyme broker gc remote-branches plan --json`; \
             enable with `[remote_branches] delete_merged = true` in .aethyme/config.toml on the \
             default branch"
        };
        Some(serde_json::json!({
            "enabled": enabled,
            "backlog": backlog,
            "next_action": next_action,
        }))
    }
}

/// Point each planned retarget at the nearest unmerged ancestor of the base
/// the merged pull request landed in. Any failed lookup fails the whole
/// decision, so the branch is kept rather than retargeted onto a branch that
/// may itself have merged and gone.
pub(crate) fn resolve_retarget_targets(
    retargets: Vec<PlannedRetarget>,
    default_branch: &str,
    merged_into: impl Fn(&str) -> Result<Option<String>, String>,
) -> Result<Vec<PlannedRetarget>, String> {
    retargets
        .into_iter()
        .map(|planned| {
            Ok(PlannedRetarget {
                to: nearest_unmerged_base(&planned.to, default_branch, &merged_into)?,
                pull_request: planned.pull_request,
            })
        })
        .collect()
}

pub(super) fn cleanup_next_action(report: &RemoteBranchCleanupReport) -> Option<String> {
    if report.stopped.is_some() {
        return Some(
            "the run stopped at a failed write and backs off; inspect the named operation with \
             `aethyme broker advanced operations` before the next run"
                .into(),
        );
    }
    if !report.enabled && report.outcomes.contains_key("would_delete") {
        return Some(
            "enable deletion with `[remote_branches] delete_merged = true` in \
             .aethyme/config.toml on the default branch"
                .into(),
        );
    }
    None
}
