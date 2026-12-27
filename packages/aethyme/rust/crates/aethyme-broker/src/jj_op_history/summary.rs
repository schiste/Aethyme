//! The summary a trim pass reports.

use super::*;

impl TrimSummary {
    pub(super) fn new(mode: Mode) -> Self {
        Self {
            rule: RuleSummary {
                ran: true,
                ..RuleSummary::default()
            },
            dry_run: mode == Mode::DryRun,
            ..Self::default()
        }
    }

    /// Whether more work may remain, so the next pass comes sooner.
    pub(super) fn busy(&self) -> bool {
        self.operations_abandoned > 0
            || self.workspaces_unmapped > 0
            || self.rule.removed > 0
            || matches!(
                self.rule.skipped.as_deref(),
                Some("workspace_lock_busy" | "recent_abandon")
            )
            || self.rule.kept_by_reason.contains_key("pass_cap")
            || self.rule.kept_by_reason.contains_key("paced")
            || matches!(
                self.abandon.as_deref(),
                Some(
                    "concurrent_head"
                        | "failed"
                        | "concurrent_head_unresolved"
                        | "repo_busy"
                        | "jj_running"
                        | "process_list_failed"
                        | "multiple_heads"
                        | "heads_moved"
                        | "working_copy_busy"
                        | "workspace_lock_busy"
                )
            )
    }
}

pub(super) fn attach_summary(summary: &TrimSummary) {
    crate::phase_telemetry::attach(
        "jj_op_history",
        serde_json::json!({
            "operation_files": summary.operation_files,
            "reachable_operations": summary.reachable_operations,
            "workspaces": summary.workspaces,
            "abandon": summary.abandon,
            "operations_abandoned": summary.operations_abandoned,
            "workspaces_remapped": summary.workspaces_remapped,
            "workspaces_unmapped": summary.workspaces_unmapped,
            "workspaces_stranded": summary.workspaces_stranded,
            "workspaces_advanced": summary.workspaces_advanced,
            "quarantine_restored": summary.quarantine_restored,
            "examined": summary.rule.examined,
            "files_deleted": summary.rule.removed,
            "operation_files_deleted": summary.operation_files_deleted,
            "view_files_deleted": summary.view_files_deleted,
            "bytes_deleted": summary.bytes_deleted,
            "lock_held_ms": summary.lock_held_ms,
            "kept_by_reason": summary.rule.kept_by_reason,
            "skipped": summary.rule.skipped,
        }),
    );
}
