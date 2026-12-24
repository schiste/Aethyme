//! Durable, observational receipts for `broker exec`.
//!
//! A receipt is deliberately not process authority: it stores no PID, argv,
//! environment, or output, and unresolved rows are never used to signal,
//! clean up, or transition a session.

use crate::error::BrokerError;
use rusqlite::{OptionalExtension as _, TransactionBehavior, params};

mod observations;
mod receipt_completion;
mod receipt_pruning;
mod receipt_reads;
mod receipt_recovery;
mod receipt_start;

use receipt_pruning::prune_terminal_guarded_exec_receipts;

const MAX_RECEIPT_LIST_LIMIT: u32 = 100;

const RETAIN_TERMINAL_RECEIPTS_PER_SESSION: i64 = 100;

/// A receipt whose command provably died with an earlier boot, with
/// `?2` the current boot id and `?3` the pre-boot cutoff (either may be NULL
/// when unknown). Only `starting`/`running` receipts qualify: one that names
/// a boot id is dead when that id differs from the current one; one written
/// without a boot id (by an older version) is dead only when its last write
/// predates the cutoff, which keeps a wide margin before the boot.
/// [`LOST_OUTCOME_SQL`] asks the same of an `outcome_unknown` receipt.
const DEAD_RECEIPT_SQL: &str = "phase IN ('starting', 'running') AND (
         (boot_id IS NOT NULL AND ?2 IS NOT NULL AND boot_id <> ?2)
         OR (boot_id IS NULL AND ?3 IS NOT NULL AND updated_at_ms < ?3))";

/// An `outcome_unknown` receipt of an earlier boot, by the same proof as
/// [`DEAD_RECEIPT_SQL`]: nothing its command started can still be running.
/// What the command did stays unknown, so a caller must hold other proof
/// that nothing of the session can be lost.
const LOST_OUTCOME_SQL: &str = "phase = 'outcome_unknown' AND (
         (boot_id IS NOT NULL AND ?2 IS NOT NULL AND boot_id <> ?2)
         OR (boot_id IS NULL AND ?3 IS NOT NULL AND updated_at_ms < ?3))";

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct GuardedExecReceipt {
    pub helper_observation: Option<HelperObservation>,
    pub receipt_id: String,
    pub session_id: i64,
    pub phase: String,
    pub command_outcome: String,
    pub exit_code: Option<i32>,
    pub ownership_audit: String,
    pub process_group_cleanup: String,
    /// A row left in `starting`, `running`, or `outcome_unknown` is not
    /// evidence that a process is still alive or has been cleaned up.
    pub process_revalidation: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// Observation of the directly supervised child only. This never completes
/// the caller's ownership audit or proves that descendants were cleaned up.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct HelperObservation {
    pub direct_child_outcome: String,
    pub exit_code: Option<i32>,
    pub observed_at_ms: i64,
    pub process_group_cleanup: String,
    pub ownership_audit: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct HelperObservationTarget {
    database: std::path::PathBuf,
    device: u64,
    inode: u64,
    session_id: i64,
    receipt_id: String,
    created_at_ms: i64,
}

impl super::BrokerStore {
    /// Whether this session still owns an unresolved coordinated operation or
    /// guarded command, not counting receipts whose command provably died
    /// with an earlier boot. Read-only: nothing is settled here.
    #[cfg(test)]
    pub(crate) fn session_has_unresolved_operations_since_boot(
        &self,
        session_id: i64,
        evidence: &crate::host_boot::BootEvidence,
    ) -> Result<bool, BrokerError> {
        self.session_has_unresolved_operations_ignoring_stale_receipts(session_id, evidence, None)
    }

    /// [`Self::session_has_unresolved_operations_since_boot`], except that a
    /// guarded command's receipt left in `starting` or `running` whose last
    /// write predates `stale_before_ms` is not counted: a command that has
    /// not written in that long, in a session idle just as long, is a
    /// receipt its killed command never settled, not a command in flight.
    /// An `outcome_unknown` receipt and every coordinated operation still
    /// count. `None` counts every receipt.
    #[cfg(test)]
    pub(crate) fn session_has_unresolved_operations_ignoring_stale_receipts(
        &self,
        session_id: i64,
        evidence: &crate::host_boot::BootEvidence,
        stale_before_ms: Option<i64>,
    ) -> Result<bool, BrokerError> {
        self.session_has_unresolved_operations_excluding(
            session_id,
            evidence,
            stale_before_ms,
            &[],
            false,
        )
    }
}

#[cfg(all(test, unix))]
pub(crate) fn helper_observation_fixture() -> (
    tempfile::TempDir,
    super::BrokerStore,
    String,
    HelperObservationTarget,
) {
    let owner = tempfile::tempdir().unwrap();
    let path = owner.path().join("broker.db");
    let conn = rusqlite::Connection::open(&path).unwrap();
    crate::schema::migrate(&conn).unwrap();
    conn.execute_batch(
        "PRAGMA foreign_keys = ON; INSERT INTO sessions (
        id, worktree_path, branch, origin, status, created_at, updated_at, last_activity_at
    ) VALUES (1, '/synthetic', 'agent/synthetic', 'adopted', 'active', 1, 1, 1);",
    )
    .unwrap();
    let mut store = super::BrokerStore {
        conn,
        path,
        _snapshot_dir: None,
        binding_scope: None,
    };
    let receipt = store.begin_guarded_exec_receipt(1).unwrap();
    store.mark_guarded_exec_running(1, &receipt).unwrap();
    let target = store
        .helper_observation_target(1, &receipt)
        .unwrap()
        .unwrap();
    (owner, store, receipt, target)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> super::super::BrokerStore {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::schema::migrate(&conn).unwrap();
        conn.execute_batch(
            "INSERT INTO sessions (
                 id, worktree_path, branch, origin, status,
                 created_at, updated_at, last_activity_at
             ) VALUES
                 (1, '/repo/one', 'agent/one', 'adopted', 'active', 1, 1, 1),
                 (2, '/repo/two', 'agent/two', 'adopted', 'active', 1, 1, 1);",
        )
        .unwrap();
        super::super::BrokerStore {
            conn,
            path: std::path::PathBuf::from(":memory:"),
            _snapshot_dir: None,
            binding_scope: None,
        }
    }

    #[cfg(unix)]
    #[test]
    fn helper_observations_are_immutable_and_do_not_complete_parent_audit() {
        let (_owner, store, receipt, target) = helper_observation_fixture();
        target.record("failed", Some(7)).unwrap();
        target.record("succeeded", Some(0)).unwrap();
        let row = store.guarded_exec_receipt(1, &receipt).unwrap().unwrap();
        assert_eq!(row.phase, "running");
        assert_eq!(row.command_outcome, "unknown");
        assert_eq!(row.ownership_audit, "not_run");
        assert_eq!(row.process_group_cleanup, "unknown");
        let encoded = serde_json::to_value(&row).unwrap();
        assert_eq!(
            encoded["helper_observation"]["direct_child_outcome"],
            "failed"
        );
        assert_eq!(encoded["helper_observation"]["exit_code"], 7);
        assert_eq!(
            encoded["helper_observation"]["process_group_cleanup"],
            "unknown"
        );
        assert_eq!(
            encoded["helper_observation"]["ownership_audit"],
            "not_run_by_helper"
        );
        let observed = row.helper_observation.unwrap();
        assert_eq!(observed.direct_child_outcome, "failed");
        assert_eq!(observed.exit_code, Some(7));
        assert_eq!(observed.process_group_cleanup, "unknown");
        assert!(store.guarded_exec_receipt(2, &receipt).unwrap().is_none());
    }

    #[cfg(unix)]
    #[test]
    fn helper_observation_refuses_changed_binding_and_database_identity() {
        let (owner, store, receipt, target) = helper_observation_fixture();
        let mut wrong = target.clone();
        wrong.created_at_ms += 1;
        assert!(
            wrong
                .record("succeeded", Some(0))
                .unwrap_err()
                .to_string()
                .contains("binding changed")
        );
        wrong = target.clone();
        wrong.session_id = 2;
        assert!(
            wrong
                .record("succeeded", Some(0))
                .unwrap_err()
                .to_string()
                .contains("binding changed")
        );
        assert!(
            store
                .guarded_exec_receipt(1, &receipt)
                .unwrap()
                .unwrap()
                .helper_observation
                .is_none()
        );
        std::fs::rename(&target.database, owner.path().join("retained.db")).unwrap();
        std::fs::write(&target.database, b"replacement").unwrap();
        assert!(
            target
                .record("succeeded", Some(0))
                .unwrap_err()
                .to_string()
                .contains("identity changed")
        );
        assert_eq!(std::fs::read(&target.database).unwrap(), b"replacement");
        std::fs::remove_file(&target.database).unwrap();
        assert!(target.record("succeeded", Some(0)).is_err());
        assert!(
            !target.database.exists(),
            "observation must not create a database"
        );
    }

    #[cfg(unix)]
    #[test]
    fn helper_observation_lock_contention_retains_unknown() {
        let (_owner, store, receipt, target) = helper_observation_fixture();
        store.conn.execute_batch("BEGIN IMMEDIATE").unwrap();
        assert!(target.record("cancelled", None).is_err());
        store.conn.execute_batch("ROLLBACK").unwrap();
        assert!(
            store
                .guarded_exec_receipt(1, &receipt)
                .unwrap()
                .unwrap()
                .helper_observation
                .is_none()
        );
    }

    #[cfg(unix)]
    #[test]
    fn helper_observations_have_an_independent_bounded_retention_budget() {
        let (_owner, mut store, first, target) = helper_observation_fixture();
        target.record("failed", Some(1)).unwrap();
        let mut newest = first.clone();
        for _ in 0..104 {
            newest = store.begin_guarded_exec_receipt(1).unwrap();
            store
                .helper_observation_target(1, &newest)
                .unwrap()
                .unwrap()
                .record("cancelled", None)
                .unwrap();
        }
        let count: i64 = store
            .conn
            .query_row(
                "SELECT count(*) FROM guarded_exec_helper_observations",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 100);
        assert!(
            store
                .guarded_exec_receipt(1, &first)
                .unwrap()
                .unwrap()
                .helper_observation
                .is_none()
        );
        assert!(
            store
                .guarded_exec_receipt(1, &newest)
                .unwrap()
                .unwrap()
                .helper_observation
                .is_some()
        );
        store
            .conn
            .execute(
                "DELETE FROM guarded_exec_receipts WHERE receipt_id = ?1",
                [newest],
            )
            .unwrap();
        let count: i64 = store
            .conn
            .query_row(
                "SELECT count(*) FROM guarded_exec_helper_observations",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 99);
    }

    #[test]
    fn receipts_preserve_dispatch_and_audit_outcomes_per_session() {
        let mut store = store();
        let receipt_id = store.begin_guarded_exec_receipt(1).unwrap();
        let starting = store.guarded_exec_receipt(1, &receipt_id).unwrap().unwrap();
        assert_eq!(starting.phase, "starting");
        assert_eq!(starting.command_outcome, "unknown");
        assert_eq!(starting.process_revalidation, "not_revalidated");

        store.mark_guarded_exec_running(1, &receipt_id).unwrap();
        store
            .complete_guarded_exec_command(1, &receipt_id, "failed", Some(3), "verified")
            .unwrap();
        store
            .finish_guarded_exec_audit(1, &receipt_id, "passed")
            .unwrap();

        let completed = store.guarded_exec_receipt(1, &receipt_id).unwrap().unwrap();
        assert_eq!(completed.phase, "completed");
        assert_eq!(completed.command_outcome, "failed");
        assert_eq!(completed.exit_code, Some(3));
        assert_eq!(completed.ownership_audit, "passed");
        assert_eq!(completed.process_group_cleanup, "verified");
        assert_eq!(completed.process_revalidation, "not_applicable");
        assert!(
            store
                .guarded_exec_receipt(2, &receipt_id)
                .unwrap()
                .is_none()
        );
    }

    /// The receipts a test session holds, by id, with their phase.
    fn phase_of(store: &super::super::BrokerStore, receipt_id: &str) -> String {
        store
            .guarded_exec_receipt(1, receipt_id)
            .unwrap()
            .unwrap()
            .phase
    }

    fn set_receipt(
        store: &super::super::BrokerStore,
        receipt_id: &str,
        boot_id: Option<&str>,
        at_ms: i64,
    ) {
        store
            .conn
            .execute(
                "UPDATE guarded_exec_receipts
                 SET boot_id = ?1, created_at_ms = ?2, updated_at_ms = ?2
                 WHERE receipt_id = ?3",
                params![boot_id, at_ms, receipt_id],
            )
            .unwrap();
    }

    /// A receipt is dead when it names another boot, or, written without a
    /// boot id, when its last write predates the cutoff. The check is
    /// read-only; settling marks exactly the dead receipts, with one event
    /// each. A receipt of the current boot, one written after the cutoff
    /// without a boot id, and an `outcome_unknown` receipt stay unresolved.
    #[test]
    fn dead_receipts_are_judged_by_boot_id_first_and_settled_only_on_request() {
        let mut store = store();
        let other_boot = store.begin_guarded_exec_receipt(1).unwrap();
        store.mark_guarded_exec_running(1, &other_boot).unwrap();
        let same_boot = store.begin_guarded_exec_receipt(1).unwrap();
        store.mark_guarded_exec_running(1, &same_boot).unwrap();
        let legacy_old = store.begin_guarded_exec_receipt(1).unwrap();
        let legacy_recent = store.begin_guarded_exec_receipt(1).unwrap();
        let ambiguous = store.begin_guarded_exec_receipt(1).unwrap();
        store.mark_guarded_exec_running(1, &ambiguous).unwrap();
        store
            .mark_guarded_exec_outcome_unknown(1, &ambiguous, "unverified")
            .unwrap();
        let cutoff = 1_000_000;
        set_receipt(&store, &other_boot, Some("boot-a"), cutoff + 5_000);
        set_receipt(&store, &same_boot, Some("boot-b"), 1_000);
        set_receipt(&store, &legacy_old, None, cutoff - 1);
        set_receipt(&store, &legacy_recent, None, cutoff + 1);
        set_receipt(&store, &ambiguous, Some("boot-a"), 1_000);
        let evidence = crate::host_boot::BootEvidence {
            boot_id: Some("boot-b".into()),
            boot_ms: Some(cutoff + crate::host_boot::PRE_BOOT_MARGIN_MS),
            cutoff_ms: Some(cutoff),
        };

        assert!(
            store
                .session_has_unresolved_operations_since_boot(1, &evidence)
                .unwrap()
        );
        assert_eq!(
            phase_of(&store, &other_boot),
            "running",
            "the check writes nothing"
        );

        assert_eq!(
            store
                .abandon_dead_guarded_exec_receipts(1, &evidence)
                .unwrap(),
            2
        );
        for settled in [&other_boot, &legacy_old] {
            let receipt = store.guarded_exec_receipt(1, settled).unwrap().unwrap();
            assert_eq!(receipt.phase, "completed");
            assert_eq!(receipt.command_outcome, "unknown");
        }
        assert_eq!(phase_of(&store, &same_boot), "running");
        assert_eq!(phase_of(&store, &legacy_recent), "starting");
        assert_eq!(phase_of(&store, &ambiguous), "outcome_unknown");
        let events: i64 = store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM events WHERE kind = ?1 AND session_id = 1",
                [crate::events::GUARDED_EXEC_RECEIPT_ABANDONED],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(events, 2);

        // Unknown boot evidence judges nothing dead.
        assert_eq!(
            store
                .abandon_dead_guarded_exec_receipts(1, &crate::host_boot::BootEvidence::default())
                .unwrap(),
            0
        );
        store
            .complete_guarded_exec_command(1, &same_boot, "succeeded", Some(0), "verified")
            .unwrap();
        store
            .mark_guarded_exec_not_started(1, &legacy_recent)
            .unwrap();
        assert!(
            store
                .session_has_unresolved_operations_since_boot(1, &evidence)
                .unwrap(),
            "an outcome_unknown receipt stays unresolved whatever its boot"
        );
        // Only a caller that asks for it, and only for an earlier boot.
        let lost = |store: &super::super::BrokerStore| {
            !store
                .session_has_unresolved_operations_excluding(1, &evidence, None, &[], true)
                .unwrap()
        };
        assert!(lost(&store));
        set_receipt(&store, &ambiguous, Some("boot-b"), 1_000);
        assert!(!lost(&store), "this boot: its processes may still run");
        set_receipt(&store, &ambiguous, None, cutoff + 1);
        assert!(!lost(&store), "no boot id and too close to the boot");
        set_receipt(&store, &ambiguous, None, cutoff - 1);
        assert!(lost(&store));
    }

    /// Past the staleness cutoff a `starting` or `running` receipt is a
    /// command that never settled; an `outcome_unknown` one still counts.
    #[test]
    fn stale_running_receipts_are_ignored_only_past_the_cutoff() {
        let mut store = store();
        let running = store.begin_guarded_exec_receipt(1).unwrap();
        store.mark_guarded_exec_running(1, &running).unwrap();
        set_receipt(&store, &running, Some("boot-b"), 5_000);
        let evidence = crate::host_boot::BootEvidence {
            boot_id: Some("boot-b".into()),
            ..Default::default()
        };
        let unresolved = |store: &super::super::BrokerStore, stale_before: Option<i64>| {
            store
                .session_has_unresolved_operations_ignoring_stale_receipts(
                    1,
                    &evidence,
                    stale_before,
                )
                .unwrap()
        };
        assert!(unresolved(&store, None));
        assert!(unresolved(&store, Some(5_000)), "written at the cutoff");
        assert!(!unresolved(&store, Some(5_001)), "written before it");
        let unknown = store.begin_guarded_exec_receipt(1).unwrap();
        store.mark_guarded_exec_running(1, &unknown).unwrap();
        store
            .mark_guarded_exec_outcome_unknown(1, &unknown, "unverified")
            .unwrap();
        set_receipt(&store, &unknown, Some("boot-b"), 1_000);
        assert!(unresolved(&store, Some(10_000)));
    }

    /// A command whose receipt was settled as abandoned and that reports
    /// its outcome after all loses nothing: the row keeps its settled state
    /// and the outcome is recorded as an event.
    #[test]
    fn a_late_outcome_for_an_abandoned_receipt_is_recorded_not_lost() {
        let mut store = store();
        let finished = store.begin_guarded_exec_receipt(1).unwrap();
        store.mark_guarded_exec_running(1, &finished).unwrap();
        let unknown = store.begin_guarded_exec_receipt(1).unwrap();
        store.mark_guarded_exec_running(1, &unknown).unwrap();
        set_receipt(&store, &finished, Some("boot-a"), 1_000);
        set_receipt(&store, &unknown, Some("boot-a"), 1_000);
        let evidence = crate::host_boot::BootEvidence {
            boot_id: Some("boot-b".into()),
            ..Default::default()
        };
        assert_eq!(
            store
                .abandon_dead_guarded_exec_receipts(1, &evidence)
                .unwrap(),
            2
        );

        store
            .complete_guarded_exec_command(1, &finished, "failed", Some(3), "verified")
            .unwrap();
        store
            .mark_guarded_exec_outcome_unknown(1, &unknown, "unverified")
            .unwrap();

        assert_eq!(phase_of(&store, &finished), "completed");
        let late: Vec<String> = {
            let mut stmt = store
                .conn
                .prepare("SELECT payload_json FROM events WHERE kind = ?1 ORDER BY id")
                .unwrap();
            stmt.query_map([crate::events::GUARDED_EXEC_RECEIPT_LATE_OUTCOME], |row| {
                row.get(0)
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
        };
        assert_eq!(late.len(), 2);
        let first: serde_json::Value = serde_json::from_str(&late[0]).unwrap();
        assert_eq!(first["command_outcome"], "failed");
        assert_eq!(first["exit_code"], 3);
        let second: serde_json::Value = serde_json::from_str(&late[1]).unwrap();
        assert_eq!(second["command_outcome"], "outcome_unknown");
        assert!(
            store
                .complete_guarded_exec_command(
                    1,
                    "ffffffffffffffffffffffffffffffff",
                    "failed",
                    Some(1),
                    "verified"
                )
                .is_err(),
            "a receipt that was never settled still refuses a stray write"
        );
    }

    #[test]
    fn terminal_receipts_are_bounded_without_pruning_unverified_outcomes() {
        let mut store = store();
        let unresolved = store.begin_guarded_exec_receipt(1).unwrap();
        store.mark_guarded_exec_running(1, &unresolved).unwrap();
        store
            .mark_guarded_exec_outcome_unknown(1, &unresolved, "unverified")
            .unwrap();

        let mut oldest_terminal = None;
        for index in 0..=RETAIN_TERMINAL_RECEIPTS_PER_SESSION {
            let receipt_id = store.begin_guarded_exec_receipt(1).unwrap();
            if index == 0 {
                oldest_terminal = Some(receipt_id.clone());
            }
            store.mark_guarded_exec_not_started(1, &receipt_id).unwrap();
        }

        let terminal_count: i64 = store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM guarded_exec_receipts
                 WHERE session_id = 1 AND phase = 'not_started'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(terminal_count, RETAIN_TERMINAL_RECEIPTS_PER_SESSION);
        assert!(
            store
                .guarded_exec_receipt(1, oldest_terminal.as_deref().unwrap())
                .unwrap()
                .is_none()
        );
        let unresolved = store.guarded_exec_receipt(1, &unresolved).unwrap().unwrap();
        assert_eq!(unresolved.phase, "outcome_unknown");
        assert_eq!(unresolved.process_group_cleanup, "unverified");
        assert_eq!(unresolved.process_revalidation, "not_revalidated");
        assert!(store.guarded_exec_receipts(2, 100).unwrap().is_empty());
    }
}
