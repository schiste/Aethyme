//! What keeps a session open: every refusal of the close judgement that can
//! be set up from outside, and what a retirement pass reports for it. A kept
//! session keeps its row, its claims and its checkout.

use super::*;

use crate::auto_cleanup::SessionRetirementDeferredReason as Deferred;
use crate::broker::AbandonedSessionCloseOutcome as Outcome;
use crate::broker::AbandonmentKeepReason as Reason;
use crate::broker::LandedSessionDecline as Decline;
use crate::session_holder::RecordedHolderProcessTable as Table;

type Hook = std::thread::LocalKey<std::cell::RefCell<Option<Box<dyn FnMut()>>>>;

/// Run `change` at a test seam of the close, for this thread, until dropped.
struct Seam(&'static Hook);

impl Seam {
    fn set(hook: &'static Hook, change: impl FnMut() + 'static) -> Self {
        hook.with(|slot| *slot.borrow_mut() = Some(Box::new(change)));
        Self(hook)
    }
}

impl Drop for Seam {
    fn drop(&mut self) {
        self.0.with(|slot| *slot.borrow_mut() = None);
    }
}

struct Case {
    _owner: tempfile::TempDir,
    _storage: crate::test_storage::TestStorage,
    broker: crate::Broker,
    session: crate::Session,
    worktree: PathBuf,
}

impl Case {
    /// An unlanded session quiet for `hours` behind a holder that is gone.
    fn quiet(hours: u64) -> Self {
        let (_owner, _storage, mut broker) = fixture("");
        let (session, worktree) = session(&mut broker, "judged session", false);
        quiet(&mut broker, &session, hours);
        Self {
            _owner,
            _storage,
            broker,
            session,
            worktree,
        }
    }

    /// A landed session with a merged pull request, quiet for three hours.
    fn merged() -> Self {
        let (_owner, _storage, mut broker) = fixture("");
        let (session, worktree) = merged_candidate(&mut broker, "landed session");
        quiet(&mut broker, &session, 3);
        Self {
            _owner,
            _storage,
            broker,
            session,
            worktree,
        }
    }

    fn abandoned(&mut self, table: &mut Table) -> Outcome {
        close_abandoned_directly(&mut self.broker, &self.session, table)
    }

    /// Run `sql` on the broker database through another connection, each time
    /// the seam fires. `{id}` is the session.
    fn on_database(&self, sql: &str) -> impl FnMut() + 'static {
        let database = self.broker.store_ref().db_path().to_path_buf();
        let sql = sql.replace("{id}", &self.session.id.to_string());
        move || {
            let connection = rusqlite::Connection::open(&database).unwrap();
            connection
                .execute_batch(&format!("PRAGMA foreign_keys = OFF; {sql}"))
                .unwrap();
        }
    }

    /// Kept for `reason`: still open, nothing removed.
    fn assert_kept(&self, table: &Table, reason: Reason) {
        assert_eq!(table.keep_reason(), Some(reason));
        assert!(
            self.broker
                .store_ref()
                .latest_session_abandoned_event(self.session.id)
                .unwrap()
                .is_none()
        );
        assert!(self.worktree.is_dir(), "a kept session keeps its checkout");
    }

    fn assert_open(&self) {
        assert!(is_open(&self.broker, self.session.id));
    }
}

fn overwrite(path: PathBuf) -> impl FnMut() + 'static {
    move || std::fs::write(&path, "not [ toml or a pointer").unwrap()
}

#[test]
fn a_session_that_is_not_open_is_left_alone() {
    let mut case = Case::quiet(80);
    let mut table = Table::default();
    let outcome = case
        .broker
        .try_close_abandoned_session(9_999, now_ms(), 72 * HOUR_MS, &mut table, true, None)
        .unwrap();
    assert_eq!(outcome, Outcome::Changed);
    assert_eq!(table.keep_reason(), Some(Reason::Changed));

    case.on_database("UPDATE sessions SET status = 'cleaned', cleanup_state = 'closed', closed_at = 1 WHERE id = {id}")();
    let mut table = Table::default();
    assert_eq!(case.abandoned(&mut table), Outcome::Changed);
    case.assert_kept(&table, Reason::Changed);
}

#[test]
fn a_checkout_whose_git_pointer_is_unreadable_keeps_the_session() {
    let mut case = Case::quiet(80);
    overwrite(case.worktree.join(".git"))();
    let mut table = Table::default();
    assert_eq!(
        case.abandoned(&mut table),
        Outcome::WorktreeActivityUnavailable
    );
    case.assert_kept(&table, Reason::WorktreeActivityUnavailable);
    case.assert_open();
}

/// A follow-up task is protected past the abandonment window when the landed
/// window is longer, unless closing it would lose nothing.
#[test]
fn a_follow_up_with_work_at_risk_is_protected_and_a_clean_one_closes() {
    for (dirty, closes) in [(true, false), (false, true)] {
        let (_owner, _storage, mut broker) = fixture("session_landed_after_hours = 200\n");
        let (session, worktree) = session(&mut broker, "reused", true);
        if dirty {
            std::fs::write(worktree.join("unsaved.txt"), "work\n").unwrap();
        }
        broker
            .store()
            .append_event(crate::events::SESSION_REUSED, Some(session.id), None)
            .unwrap();
        quiet(&mut broker, &session, 80);
        let mut table = Table::default();
        let outcome = close_abandoned_directly(&mut broker, &session, &mut table);
        if closes {
            assert_eq!(outcome, Outcome::Closed);
        } else {
            assert_eq!(outcome, Outcome::NotDue);
            assert_eq!(table.keep_reason(), Some(Reason::FollowUpProtected));
            assert!(is_open(&broker, session.id));
            assert_eq!(
                std::fs::read_to_string(worktree.join("unsaved.txt")).unwrap(),
                "work\n"
            );
        }
    }
}

/// The no-work window needs a holder that is provably gone.
#[test]
fn the_no_work_window_keeps_a_holder_that_is_not_provably_gone() {
    let (_owner, _storage, mut broker) = fixture("");
    let (unbound, _) = no_work_session(&mut broker, "never bound");
    age(&mut broker, &unbound, 5);
    let mut table = Table::default();
    assert_eq!(
        close_no_work_directly(&mut broker, &unbound, &mut table),
        Outcome::NotDue
    );
    assert_eq!(table.keep_reason(), Some(Reason::NoWorkHolderUnbound));

    let (current, _) = no_work_session(&mut broker, "holder still here");
    let mut table = held_by_live_holder(&mut broker, &current, &live_holder(), 5);
    assert_eq!(
        close_no_work_directly(&mut broker, &current, &mut table),
        Outcome::ActiveProcess
    );
    assert_eq!(table.keep_reason(), Some(Reason::NoWorkHolderAlive));

    let (unseen, _) = no_work_session(&mut broker, "holder not observable");
    quiet(&mut broker, &unseen, 5);
    let mut table = Table::default();
    let outcome = broker
        .try_close_no_work_session(unseen.id, now_ms(), 4 * HOUR_MS, &mut table, false, None)
        .unwrap();
    assert_eq!(outcome, Outcome::HolderUnavailable);
    assert_eq!(table.keep_reason(), Some(Reason::HolderUnknown));
    for session in [&unbound, &current, &unseen] {
        assert!(is_open(&broker, session.id), "{:?}", session.task);
    }
}

/// Without a process listing nothing closes: not the landed lane, which calls
/// an unobserved holder a spent budget, and not the abandonment window.
#[test]
fn a_pass_that_may_not_list_processes_closes_nothing() {
    let mut merged = Case::merged();
    let mut table = Table::default();
    let outcome = merged
        .broker
        .try_close_merged_pull_request_session(
            merged.session.id,
            now_ms(),
            2 * HOUR_MS,
            &mut table,
            false,
            None,
        )
        .unwrap();
    assert_eq!(outcome, declined(Decline::BudgetExhausted));
    merged.assert_kept(&table, Reason::LandedDeclined);

    // The holder is known gone from the table, but no listing was taken.
    let mut table = gone_holder_table(&merged.broker, &merged.session);
    let outcome = merged
        .broker
        .try_close_merged_pull_request_session(
            merged.session.id,
            now_ms(),
            2 * HOUR_MS,
            &mut table,
            false,
            None,
        )
        .unwrap();
    assert_eq!(outcome, declined(Decline::HolderUnknown));
    merged.assert_kept(&table, Reason::LandedDeclined);

    let mut case = Case::quiet(80);
    let mut table = gone_holder_table(&case.broker, &case.session);
    let outcome = case
        .broker
        .try_close_abandoned_session(
            case.session.id,
            now_ms(),
            72 * HOUR_MS,
            &mut table,
            false,
            None,
        )
        .unwrap();
    assert_eq!(outcome, Outcome::HolderUnavailable);
    case.assert_kept(&table, Reason::HolderUnknown);
    case.assert_open();
}

#[test]
fn a_lock_or_marker_that_cannot_be_used_keeps_the_session() {
    let mut case = Case::quiet(80);
    let lock = case.broker.main_root().join(format!(
        ".aethyme/run/session-operation-{}.lock",
        case.session.id
    ));
    let _ = std::fs::remove_file(&lock);
    std::fs::create_dir_all(&lock).unwrap();
    let mut table = Table::default();
    assert_eq!(
        case.abandoned(&mut table),
        Outcome::OperationEvidenceUnavailable
    );
    case.assert_kept(&table, Reason::OperationGuardUnavailable);
    case.assert_open();

    let mut case = Case::quiet(80);
    quiet_with_task_lease(&mut case.broker, &case.session, 80);
    std::fs::create_dir_all(case.worktree.join(".aethyme")).unwrap();
    std::fs::write(case.worktree.join(".aethyme/run"), "in the way").unwrap();
    let mut table = gone_holder_table(&case.broker, &case.session);
    assert_eq!(
        case.abandoned(&mut table),
        Outcome::OperationEvidenceUnavailable
    );
    case.assert_kept(&table, Reason::ArtifactProtocolUnavailable);
    case.assert_open();
}

/// What changes between the first evidence and the operation claim is read
/// again under it.
#[test]
fn a_session_that_changes_under_the_operation_claim_is_kept() {
    let now = now_ms();
    let own = std::process::id();
    let changes = [
        (
            "DELETE FROM sessions WHERE id = {id}".to_string(),
            Outcome::Changed,
            Reason::Changed,
        ),
        (
            "UPDATE sessions SET status = 'cleaned', cleanup_state = 'closed', closed_at = 1 \
             WHERE id = {id}"
                .to_string(),
            Outcome::Changed,
            Reason::Changed,
        ),
        (
            format!(
                "UPDATE sessions SET last_activity_at = {} WHERE id = {{id}}",
                now + 60_000
            ),
            Outcome::NotDue,
            Reason::RecentActivity,
        ),
        (
            format!("UPDATE sessions SET pid = {own} WHERE id = {{id}}"),
            Outcome::ActiveProcess,
            Reason::SessionPidAlive,
        ),
        (
            "INSERT INTO events (ts, kind, session_id, payload_json) \
             SELECT ts, kind, session_id, payload_json FROM events WHERE session_id = {id} \
             AND kind = 'session.holder_bound' ORDER BY id DESC LIMIT 1"
                .to_string(),
            Outcome::Changed,
            Reason::Changed,
        ),
    ];
    for (sql, expected, reason) in changes {
        let mut case = Case::quiet(80);
        let _seam = Seam::set(
            &crate::broker::UNDER_OPERATION_CLAIM,
            case.on_database(&sql),
        );
        let mut table = Table::default();
        assert_eq!(case.abandoned(&mut table), expected, "{sql}");
        case.assert_kept(&table, reason);
    }

    let mut case = Case::quiet(80);
    let _seam = Seam::set(
        &crate::broker::UNDER_OPERATION_CLAIM,
        overwrite(case.worktree.join(".git")),
    );
    let mut table = Table::default();
    assert_eq!(
        case.abandoned(&mut table),
        Outcome::WorktreeActivityUnavailable
    );
    case.assert_kept(&table, Reason::WorktreeActivityUnavailable);
    case.assert_open();
}

/// The settings a landed close rests on are read again under the claim.
#[test]
fn a_setting_that_changes_under_the_claim_keeps_a_landed_session() {
    let changes = [
        (
            ".aethyme/broker.toml",
            "not [ toml",
            Outcome::OperationEvidenceUnavailable,
            Reason::PolicyUnavailable,
        ),
        (
            ".aethyme/broker.toml",
            "[retention]\nsession_abandoned_after_hours = 72\nsession_merged_after_hours = 48\n",
            Outcome::Changed,
            Reason::Changed,
        ),
        (
            ".aethyme/config.toml",
            "not [ toml",
            declined(Decline::PolicyUnavailable),
            Reason::LandedDeclined,
        ),
    ];
    for (file, text, expected, reason) in changes {
        let mut case = Case::merged();
        let path = case.broker.main_root().join(file);
        let _seam = Seam::set(&crate::broker::UNDER_OPERATION_CLAIM, move || {
            std::fs::write(&path, text).unwrap()
        });
        let mut table = Table::default();
        assert_eq!(
            close_directly(&mut case.broker, &case.session, &mut table),
            expected,
            "{file}: {text}"
        );
        case.assert_kept(&table, reason);
        case.assert_open();
    }
}

/// A file written after the proof, with an older time than anything already
/// there, moves no timestamp: only the last listing of the checkout sees it.
#[test]
fn work_that_leaves_no_newer_timestamp_is_still_seen_before_the_close() {
    let mut case = Case::merged();
    let late = case.worktree.join("late");
    let mut table = Table::default();
    let written = late.clone();
    table.install_before_landed_close_for_test(Box::new(move || {
        std::fs::create_dir_all(&written).unwrap();
        std::fs::write(written.join("unsaved.txt"), "work\n").unwrap();
        crate::worktree_status_activity::age_tree_for_test(
            &written,
            std::time::SystemTime::now() - Duration::from_secs(30 * 60 * 60),
        );
    }));
    assert_eq!(
        close_directly(&mut case.broker, &case.session, &mut table),
        declined(Decline::MovedBeforeClose)
    );
    case.assert_kept(&table, Reason::LandedDeclined);
    case.assert_open();
    assert!(late.join("unsaved.txt").is_file());
}

#[test]
fn another_merge_recorded_during_the_close_keeps_the_session() {
    let mut case = Case::merged();
    let link = case.on_database(
        "INSERT INTO pull_request_session_links (repository, pr_number, session_id, linked_at, link_source) VALUES ('fixture', 77, {id}, 1, 'watch'); \
         INSERT INTO pull_request_milestones (repository, pr_number, merged_at, first_seen_at, updated_at) VALUES ('fixture', 77, 2, 1, 1)",
    );
    let mut table = Table::default();
    table.install_before_landed_close_for_test(Box::new(link));
    assert_eq!(
        close_directly(&mut case.broker, &case.session, &mut table),
        Outcome::Changed
    );
    case.assert_kept(&table, Reason::Changed);
    case.assert_open();
}

/// The last checks, under the lifecycle claim.
#[test]
fn what_happens_between_the_second_look_and_the_close_keeps_the_session() {
    // Another session registered on the same checkout.
    let mut case = Case::quiet(80);
    let _seam = Seam::set(
        &crate::broker::AFTER_SECOND_LOOK,
        case.on_database(
            "CREATE TEMP TABLE twin AS SELECT * FROM sessions WHERE id = {id}; \
             UPDATE twin SET id = id + 1000, branch = branch || '-twin'; \
             INSERT INTO sessions SELECT * FROM twin",
        ),
    );
    let mut table = Table::default();
    assert_eq!(case.abandoned(&mut table), Outcome::OperationActive);
    case.assert_kept(&table, Reason::StartReserved);
    case.assert_open();
    drop(_seam);

    // The checkout's HEAD can no longer be read.
    let mut case = Case::quiet(80);
    let head = crate::git::checked_worktree_git_dir(&case.worktree)
        .unwrap()
        .unwrap()
        .join("HEAD");
    let _seam = Seam::set(&crate::broker::AFTER_SECOND_LOOK, overwrite(head));
    let mut table = Table::default();
    assert_eq!(
        case.abandoned(&mut table),
        Outcome::WorktreeActivityUnavailable
    );
    case.assert_kept(&table, Reason::WorktreeActivityUnavailable);
    case.assert_open();
    drop(_seam);

    // The row moves just before the compare-and-set.
    let mut case = Case::quiet(80);
    let _seam = Seam::set(
        &crate::broker::BEFORE_CLOSE_CAS,
        case.on_database(
            "UPDATE sessions SET last_activity_at = last_activity_at + 1 WHERE id = {id}",
        ),
    );
    let mut table = Table::default();
    assert_eq!(case.abandoned(&mut table), Outcome::Changed);
    case.assert_kept(&table, Reason::Changed);
    case.assert_open();
    drop(_seam);

    // The close itself fails: an error, and nothing half closed.
    let mut case = Case::quiet(80);
    let _seam = Seam::set(
        &crate::broker::BEFORE_CLOSE_CAS,
        case.on_database(
            "CREATE TRIGGER refuse_close BEFORE UPDATE ON sessions \
             BEGIN SELECT RAISE(ABORT, 'close refused'); END",
        ),
    );
    let mut table = Table::default();
    let error = case
        .broker
        .try_close_abandoned_session(
            case.session.id,
            now_ms(),
            72 * HOUR_MS,
            &mut table,
            true,
            None,
        )
        .unwrap_err();
    assert!(error.to_string().contains("close refused"), "{error}");
    case.assert_open();
    assert!(case.worktree.is_dir());
}

/// The retirement pass reports why it left a session, and leaves it open.
#[test]
fn a_retirement_pass_reports_each_session_it_could_not_judge() {
    type Setup = fn(&mut Case) -> Option<Box<dyn std::any::Any>>;
    let cases: [(&str, Setup, fn(i64) -> Deferred); 6] = [
        (
            "unreadable holder",
            |case| {
                case.broker
                    .store()
                    .append_event(
                        crate::events::SESSION_HOLDER_BOUND,
                        Some(case.session.id),
                        Some("{}"),
                    )
                    .unwrap();
                None
            },
            |session_id| Deferred::HolderLivenessUnavailable { session_id },
        ),
        (
            "explicit claim",
            |case| {
                case.broker
                    .store()
                    .claim_lease(case.session.id, "base.txt", None)
                    .unwrap();
                None
            },
            |session_id| Deferred::LeaseLivenessUnavailable { session_id },
        ),
        (
            "unreadable checkout",
            |case| {
                overwrite(case.worktree.join(".git"))();
                None
            },
            |session_id| Deferred::WorktreeActivityUnavailable { session_id },
        ),
        (
            "busy operation guard",
            |case| {
                let guard = crate::file_lock::try_acquire_session_operation_guard(
                    case.broker.main_root(),
                    case.session.id,
                    crate::file_lock::SessionOperationLockMode::Shared,
                )
                .unwrap()
                .unwrap();
                Some(Box::new(guard))
            },
            |session_id| Deferred::OperationGuardBusy { session_id },
        ),
        (
            "busy lifecycle claim",
            |case| {
                let claim = case
                    .broker
                    .try_claim_worktree_lifecycle("test")
                    .unwrap()
                    .unwrap();
                Some(Box::new(claim))
            },
            |session_id| Deferred::LifecycleBusy { session_id },
        ),
        (
            "unreadable close policy",
            |case| {
                overwrite(case.broker.main_root().join(".aethyme/config.toml"))();
                None
            },
            |session_id| Deferred::OperationEvidenceUnavailable { session_id },
        ),
    ];
    for (name, setup, expected) in cases {
        let mut case = Case::quiet(80);
        let _held = setup(&mut case);
        let report = case
            .broker
            .retire_abandoned_sessions_for_recovery(None)
            .unwrap();
        assert_eq!(report.sessions_retired, 0, "{name}: {report:#?}");
        assert!(
            report
                .retirement_deferred_reasons
                .contains(&expected(case.session.id)),
            "{name}: {report:#?}"
        );
        case.assert_open();
        assert!(case.worktree.is_dir(), "{name}");
    }

    let mut case = Case::quiet(80);
    overwrite(case.broker.main_root().join(".aethyme/broker.toml"))();
    let report = case
        .broker
        .retire_abandoned_sessions_for_recovery(None)
        .unwrap();
    assert!(
        matches!(
            report.retirement_deferred_reasons.first(),
            Some(Deferred::RetentionPolicyUnavailable { .. })
        ),
        "{report:#?}"
    );
    assert_eq!(report.sessions_retired, 0);
    case.assert_open();
}

/// A writer holding the database at the close stops the pass there: nothing
/// is closed, and the next pass judges the session again.
#[test]
fn a_busy_database_stops_the_pass_without_closing() {
    let mut case = Case::quiet(80);
    let database = case.broker.store_ref().db_path().to_path_buf();
    let writer = std::rc::Rc::new(std::cell::RefCell::new(None));
    let held = writer.clone();
    let seam = Seam::set(&crate::broker::BEFORE_CLOSE_CAS, move || {
        let connection = rusqlite::Connection::open(&database).unwrap();
        connection.execute_batch("BEGIN IMMEDIATE").unwrap();
        *held.borrow_mut() = Some(connection);
    });
    let report = case
        .broker
        .retire_abandoned_sessions_for_recovery(None)
        .unwrap();
    assert!(
        report
            .retirement_deferred_reasons
            .contains(&Deferred::DatabaseBusy {
                session_id: case.session.id
            }),
        "{report:#?}"
    );
    assert_eq!(report.sessions_retired, 0);
    case.assert_open();
    drop(seam);
    drop(writer.borrow_mut().take());

    let report = case
        .broker
        .retire_abandoned_sessions_for_recovery(None)
        .unwrap();
    assert_eq!(report.sessions_retired, 1, "{report:#?}");
}
