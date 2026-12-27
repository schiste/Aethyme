//! Filling in the report of a pass.

use super::*;

impl RunReport {
    pub(super) fn new(config: &TranscriptsConfig, apply: bool) -> Self {
        Self {
            schema: RUN_SCHEMA,
            enabled: config.archive,
            enabled_source: config.enabled_source,
            first_run_gate: Gate::Open,
            apply,
            lock: "not_taken",
            examined: 0,
            record_tails_read: 0,
            kept_by_known_links: 0,
            kept_by_processes: 0,
            link_discovery: "not_run",
            scan_entries_listed: 0,
            scan_entries_stated: 0,
            eligible: Vec::new(),
            eligible_bytes: 0,
            archived: Vec::new(),
            bytes_in: 0,
            bytes_out: 0,
            resumed: 0,
            verify_failures: 0,
            skipped: BTreeMap::new(),
            skipped_examples: Vec::new(),
            leftover_temps_removed: 0,
            reconciled_missing: 0,
            unreadable_entries: 0,
            scan_truncated: false,
            broker_databases: 0,
            links_added: 0,
            linkage_degraded: false,
            linkage_issues: LinkageIssues::default(),
            open_listings: 0,
            open_observation_refreshes: 0,
            open_files_judged: 0,
            open_files_judged_max_per_observation: 0,
            removal_batches: 0,
            removals_refused_open: 0,
            removals_refused_unobserved: 0,
            removals_refused_changed: 0,
            full_sync_fallbacks: 0,
            paced_bytes_per_second: None,
            pacing_slept_ms: 0,
            budget_exhausted: false,
            insufficient_space: false,
            phases_ms: BTreeMap::new(),
            warnings: Vec::new(),
        }
    }

    /// Count a skip without an example.
    pub(super) fn count_skip(&mut self, reason: SkipReason) {
        *self.skipped.entry(reason.label().to_string()).or_default() += 1;
        if reason == SkipReason::VerifyFailed {
            self.verify_failures += 1;
        }
    }

    /// Count a skip and keep an example (except for the routine ones).
    pub(super) fn skip(&mut self, transcript: &Transcript, reason: SkipReason, detail: &str) {
        self.count_skip(reason);
        let routine = matches!(
            reason,
            SkipReason::TooRecent
                | SkipReason::RecentRecord
                | SkipReason::RecentSessionActivity
                | SkipReason::DestinationConflictBackoff
        );
        if !routine && self.skipped_examples.len() < MAX_SKIPPED_EXAMPLES {
            self.skipped_examples.push(SkippedView {
                path: transcript.path.clone(),
                agent_session_id: transcript.agent_session_id.clone(),
                reason,
                detail: detail.to_string(),
            });
        }
    }

    pub(super) fn phase(&mut self, name: &'static str, elapsed: Duration) {
        *self.phases_ms.entry(name.to_string()).or_default() += elapsed.as_millis() as u64;
        crate::phase_telemetry::add(name, elapsed);
    }
}
