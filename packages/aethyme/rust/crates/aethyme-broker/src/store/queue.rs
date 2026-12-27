use super::*;

mod checkpoints;
mod gate_cache;
mod gate_history;
mod insight_events;
mod insight_snapshot;
mod insights;
mod measurement;
mod merge_promotion;
mod merge_submission;
mod pull_request_links;
mod pull_request_milestones;
mod pull_request_owners;
mod queue_entries;
mod recommendation_history;
mod reconciliation;
mod representations;
mod session_activity;
mod session_history;
mod session_queue_entries;
mod verified_merges;

impl BrokerStore {
    /// A queue entry is reused for every simulation of the same session head.
    /// Rebind it to the base actually replayed, even when the result is a
    /// conflict or content-empty and no verification candidate will follow.
    pub(crate) fn begin_merge_simulation(
        &mut self,
        entry_id: i64,
        base: &str,
    ) -> Result<(), BrokerError> {
        self.set_merge_status_inner(
            entry_id,
            MergeStatus::Simulating,
            None,
            None,
            None,
            Some(base),
        )
    }
}

#[cfg(test)]
mod finish_history_query_tests {
    use super::*;

    fn new_session(name: &str, root: &std::path::Path) -> NewSession {
        NewSession {
            worktree_path: root
                .join(format!("{name}-worktree"))
                .to_string_lossy()
                .into_owned(),
            branch: format!("agent/finish-history-{name}"),
            origin: SessionOrigin::Spawned,
            task: Some(name.to_owned()),
            diff_base: None,
            adoption_base: None,
            adopted_head: None,
            repository_contract: None,
            pid: None,
            command: None,
            log_path: None,
            agent_identity: None,
        }
    }

    #[test]
    fn latest_finish_queue_entries_ignore_unrelated_history_and_keep_id_order() {
        let temp = tempfile::tempdir().unwrap();
        let mut store = BrokerStore::open(&temp.path().join("broker.db")).unwrap();
        let target = store
            .register_session(&new_session("target", temp.path()))
            .unwrap();
        let unrelated = store
            .register_session(&new_session("unrelated", temp.path()))
            .unwrap();

        let old_target_head = store.submit(target.id, "target-old-head", "base").unwrap();
        for index in 0..128 {
            store
                .submit(unrelated.id, &format!("unrelated-before-{index}"), "base")
                .unwrap();
        }
        let current_target_head = store
            .submit(target.id, "target-current-head", "base")
            .unwrap();
        for index in 128..256 {
            store
                .submit(unrelated.id, &format!("unrelated-after-{index}"), "base")
                .unwrap();
        }

        let latest_for_session = store
            .latest_merge_queue_for_session(target.id)
            .unwrap()
            .unwrap();
        let old_head_and_latest = store
            .latest_merge_queue_for_session_and_head(target.id, "target-old-head")
            .unwrap();
        let current_head_and_latest = store
            .latest_merge_queue_for_session_and_head(target.id, "target-current-head")
            .unwrap();
        let missing_head_and_latest = store
            .latest_merge_queue_for_session_and_head(target.id, "no-target-row")
            .unwrap();

        assert_eq!(latest_for_session.id, current_target_head.id);
        assert_eq!(old_head_and_latest.len(), 2);
        assert_eq!(old_head_and_latest[0].id, old_target_head.id);
        assert_eq!(old_head_and_latest[1].id, current_target_head.id);
        assert_eq!(current_head_and_latest.len(), 1);
        assert_eq!(current_head_and_latest[0].id, current_target_head.id);
        assert_eq!(missing_head_and_latest.len(), 1);
        assert_eq!(missing_head_and_latest[0].id, current_target_head.id);
    }
}
