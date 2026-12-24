//! Storage for explicit session stacks and the remote session-branch cleanup
//! ledger (schema v66). The decisions live in `crate::session_stack` and
//! `crate::remote_branch_cleanup`; this module only reads and writes rows.

use super::BrokerStore;
use crate::error::BrokerError;
use crate::session_stack::{ParentState, SessionStack};
use rusqlite::{OptionalExtension as _, params};

mod branch_decision_counts;
mod remote_branches;
mod stack_queries;
mod stack_records;
mod stack_updates;

pub(crate) use remote_branches::RemoteBranchDecisionRow;
use stack_records::STACK_SELECT;
use stack_records::stack_from_row;

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, BrokerStore) {
        let dir = tempfile::tempdir().unwrap();
        let store = BrokerStore::open(&dir.path().join("broker.db")).unwrap();
        (dir, store)
    }

    fn insert_session(store: &BrokerStore, id: i64, branch: &str, status: &str, cleanup: &str) {
        store
            .conn
            .execute(
                "INSERT INTO sessions (id, worktree_path, branch, origin, status, cleanup_state,
                     created_at, updated_at, last_activity_at)
                 VALUES (?1, ?2, ?3, 'spawned', ?4, ?5, 0, 0, 0)",
                params![id, format!("/w/{id}"), branch, status, cleanup],
            )
            .unwrap();
    }

    #[test]
    fn a_stack_round_trips_and_moves_its_base() {
        let (_dir, mut store) = store();
        insert_session(&store, 1, "agent/parent", "active", "open");
        insert_session(&store, 2, "agent/child", "active", "open");
        let stack = store
            .insert_session_stack(2, 1, "agent/parent", "abc")
            .unwrap();
        assert_eq!(stack.base_branch, "agent/parent");
        assert_eq!(stack.parent_state, ParentState::Open);
        assert_eq!(stack.last_parent_tip.as_deref(), Some("abc"));
        assert_eq!(store.session_stack_children(1).unwrap().len(), 1);
        assert_eq!(
            store
                .open_sessions_stacked_on_branch("agent/parent")
                .unwrap(),
            vec![2]
        );
        store
            .set_session_stack_parent_state(2, ParentState::Merged, Some(7), Some("h"), Some("m"))
            .unwrap();
        store.set_session_stack_base(2, "main").unwrap();
        let stack = store.session_stack(2).unwrap().unwrap();
        assert_eq!(stack.parent_state, ParentState::Merged);
        assert_eq!(stack.base_branch, "main");
        assert_eq!(stack.parent_pr_number, Some(7));
        assert!(stack.retargeted_at.is_some());
        // Still started from the parent branch, so it keeps protecting it.
        assert_eq!(
            store
                .open_sessions_stacked_on_branch("agent/parent")
                .unwrap(),
            vec![2]
        );
        assert_eq!(store.open_session_stacks().unwrap().len(), 1);
    }

    #[test]
    fn a_closed_child_still_protects_its_parent_branch_until_it_is_cleaned() {
        let (_dir, mut store) = store();
        insert_session(&store, 1, "agent/parent", "cleaned", "cleaned");
        insert_session(&store, 2, "agent/child", "exited", "closed");
        insert_session(&store, 3, "agent/gone", "cleaned", "cleaned");
        store
            .insert_session_stack(2, 1, "agent/parent", "abc")
            .unwrap();
        store
            .insert_session_stack(3, 1, "agent/parent", "abc")
            .unwrap();
        // A closed child can be restored, so it keeps the parent branch; a
        // cleaned one does not.
        assert_eq!(
            store
                .open_sessions_stacked_on_branch("agent/parent")
                .unwrap(),
            vec![2]
        );
        // Reconcile and status still only follow open children.
        assert!(store.open_session_stacks().unwrap().is_empty());
    }

    #[test]
    fn cleanup_candidates_are_cleaned_agent_branches_without_a_final_decision() {
        let (_dir, mut store) = store();
        insert_session(&store, 1, "agent/done", "cleaned", "cleaned");
        insert_session(&store, 2, "agent/open", "active", "open");
        insert_session(&store, 3, "feature/x", "cleaned", "cleaned");
        insert_session(&store, 4, "agent/deleted", "cleaned", "cleaned");
        insert_session(&store, 5, "agent/kept", "cleaned", "cleaned");
        store
            .record_remote_branch_decision(&RemoteBranchDecisionRow {
                session_id: 4,
                branch: "agent/deleted",
                outcome: "deleted",
                reason: "merged",
                pr_number: Some(1),
                expected_oid: Some("abc"),
            })
            .unwrap();
        store
            .record_remote_branch_decision(&RemoteBranchDecisionRow {
                session_id: 5,
                branch: "agent/kept",
                outcome: "kept",
                reason: "remote_tip_moved",
                pr_number: None,
                expected_oid: None,
            })
            .unwrap();
        let candidates = store.remote_branch_cleanup_candidates(10).unwrap();
        // Never-decided first, then the least recently kept.
        assert_eq!(
            candidates,
            vec![(1, "agent/done".to_string()), (5, "agent/kept".to_string())]
        );
        assert_eq!(store.remote_branch_cleanup_backlog().unwrap(), 2);
        assert!(store.every_session_on_branch_cleaned("agent/done").unwrap());
        assert!(!store.every_session_on_branch_cleaned("agent/open").unwrap());
        store
            .record_remote_branch_decision(&RemoteBranchDecisionRow {
                session_id: 5,
                branch: "agent/kept",
                outcome: "deleted",
                reason: "merged",
                pr_number: Some(2),
                expected_oid: Some("def"),
            })
            .unwrap();
        let counts = store.remote_branch_decision_counts().unwrap();
        assert_eq!(counts, vec![("deleted".into(), "merged".into(), 2)]);
        let attempts: i64 = store
            .conn
            .query_row(
                "SELECT attempts FROM remote_branch_cleanup WHERE session_id = 5",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(attempts, 2);
    }
}
