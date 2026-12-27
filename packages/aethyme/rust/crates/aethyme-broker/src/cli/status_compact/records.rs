//! Counts and bounded lists of the compact document.

use super::*;

#[derive(Debug, Serialize)]
pub(super) struct CompactSummary {
    pub(super) message: String,
    pub(super) live_sessions: usize,
    pub(super) active_sessions: usize,
    pub(super) idle_sessions: usize,
    pub(super) stale_sessions: usize,
    pub(super) dirty_sessions: Option<usize>,
    pub(super) overlap_count: usize,
    pub(super) promoted_conflict_count: Option<usize>,
    pub(super) integration_relation: crate::StatusIntegrationRelation,
    pub(super) integration_ahead_main_commits: Option<u64>,
    pub(super) integration_head: Option<String>,
    pub(super) baseline_ref: Option<String>,
    pub(super) baseline_head: Option<String>,
    pub(super) main_head: Option<String>,
    pub(super) integration_ahead_local_main_commits: Option<u64>,
    pub(super) may_move_integration: bool,
    pub(super) commands: Vec<String>,
    pub(super) unknown_fields: Vec<&'static str>,
}

impl CompactSummary {
    pub(super) fn from_brief(summary: crate::StatusSummary) -> Self {
        let integration_checked =
            summary.integration_relation != crate::StatusIntegrationRelation::NotChecked;
        let integration_ahead_main_commits =
            integration_checked.then_some(summary.integration_ahead_main_commits);
        let integration_head = integration_checked.then_some(summary.integration_head);
        let baseline_ref = integration_checked.then_some(summary.baseline_ref);
        let baseline_head = integration_checked.then_some(summary.baseline_head);
        let main_head = integration_checked.then_some(summary.main_head);
        let integration_ahead_local_main_commits =
            integration_checked.then_some(summary.integration_ahead_local_main_commits);
        let mut unknown_fields = vec!["dirty_sessions", "promoted_conflict_count"];
        if integration_ahead_main_commits.is_none() {
            unknown_fields.push("integration_ahead_main_commits");
        }
        if integration_head.is_none() {
            unknown_fields.push("integration_head");
        }
        if baseline_ref.is_none() {
            unknown_fields.push("baseline_ref");
        }
        if baseline_head.is_none() {
            unknown_fields.push("baseline_head");
        }
        if main_head.is_none() {
            unknown_fields.push("main_head");
        }
        if integration_ahead_local_main_commits.is_none() {
            unknown_fields.push("integration_ahead_local_main_commits");
        }
        Self {
            message: "No current broker session in this checkout.".into(),
            live_sessions: summary.live_sessions,
            active_sessions: summary.active_sessions,
            idle_sessions: summary.idle_sessions,
            stale_sessions: summary.stale_sessions,
            dirty_sessions: None,
            overlap_count: summary.overlap_count,
            promoted_conflict_count: None,
            integration_relation: summary.integration_relation,
            integration_ahead_main_commits,
            integration_head,
            baseline_ref,
            baseline_head,
            main_head,
            integration_ahead_local_main_commits,
            may_move_integration: summary.may_move_integration,
            commands: vec!["aethyme broker start --task \"<task>\"".into()],
            unknown_fields,
        }
    }
}

#[derive(Debug, Serialize)]
pub(super) struct BoundedRecords {
    pub(super) count: usize,
    pub(super) omitted_count: usize,
    pub(super) records: [(); 0],
}

impl BoundedRecords {
    pub(super) fn new(count: usize) -> Self {
        Self {
            count,
            omitted_count: count,
            records: [],
        }
    }
}
