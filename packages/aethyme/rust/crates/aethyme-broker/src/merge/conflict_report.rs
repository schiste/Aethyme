//! What the conflict report says about the other side.

use super::*;

impl Broker {
    /// Integration-side commits that touched each conflicting path, for the
    /// conflict report only: best effort, bounded, never blocking `submit`.
    pub(super) fn integration_commits_touching_paths(
        &self,
        session_parent: &str,
        integration_head: &str,
        paths: &[String],
    ) -> std::collections::BTreeMap<String, Vec<String>> {
        let _span = crate::phase_telemetry::span("submission_conflict_history");
        let repo = self.repo_handle();
        let Ok(base) = repo.merge_base(session_parent, integration_head) else {
            return Default::default();
        };
        match repo.first_parent_commits_touching_paths(
            &base,
            integration_head,
            paths,
            CONFLICT_HISTORY_MAX_COMMITS,
            CONFLICT_HISTORY_PER_PATH,
            CONFLICT_HISTORY_BUDGET,
        ) {
            Ok(found) => found,
            Err(_) => {
                crate::phase_telemetry::add(
                    "submission_conflict_history_unavailable",
                    std::time::Duration::ZERO,
                );
                Default::default()
            }
        }
    }

    pub(crate) fn queue_entry(&mut self, entry_id: i64) -> Result<MergeQueueEntry, BrokerOpError> {
        self.store()
            .merge_queue()?
            .into_iter()
            .find(|e| e.id == entry_id)
            .ok_or(crate::BrokerError::SessionNotFound(entry_id).into())
    }

    /// Sessions (other than `submitter`) holding active leases on any of
    /// the conflicted paths — the "who am I fighting with" signal.
    pub(super) fn blocking_sessions(
        &mut self,
        submitter: i64,
        conflicts: &[String],
    ) -> Result<Vec<i64>, BrokerOpError> {
        let leases = self.store().active_leases()?;
        let mut blocking: Vec<i64> = leases
            .iter()
            .filter(|lease| lease.session_id != submitter)
            .filter(|lease| {
                conflicts.iter().any(|conflict| {
                    conflict == &lease.path
                        || (lease.path.ends_with('/') && conflict.starts_with(&lease.path))
                })
            })
            .map(|lease| lease.session_id)
            .collect();
        blocking.sort_unstable();
        blocking.dedup();
        Ok(blocking)
    }
}
