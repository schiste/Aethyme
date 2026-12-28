//! Folders left behind by cleaned sessions.

use super::*;

/// A folder left behind by a session already recorded as cleaned is
/// stripped, judged and retired by the leftover lap, and counted.
#[test]
fn a_cleaned_sessions_leftover_folder_is_retired() {
    let (_owner, _storage, mut broker) = fixture();
    exclude_node_modules(&broker);
    let (session, worktree) = closed(&mut broker, "leftover", |_| {});
    std::fs::create_dir_all(worktree.join("node_modules/dep")).unwrap();
    std::fs::write(worktree.join("node_modules/dep/index.js"), "x\n").unwrap();
    std::fs::write(
        worktree.join("node_modules/.modules.yaml"),
        "layoutVersion: 5\n",
    )
    .unwrap();
    broker
        .store()
        .set_session_status(session.id, crate::SessionStatus::Cleaned, None)
        .unwrap();
    assert!(is_cleaned(&broker, session.id));
    assert!(worktree.exists(), "the folder outlived its cleaned record");

    let report = run(&mut broker);

    assert_eq!(report.strip.directories_stripped, 1, "{report:#?}");
    assert_eq!(report.retired_cleaned_leftovers, 1, "{report:#?}");
    assert!(retired_away(&worktree));
    let progress = broker.checkout_strip_progress();
    let today = progress.days.values().last().expect("a day recorded");
    assert_eq!(today.cleaned_leftovers_retired, 1, "{progress:#?}");
    assert!(today.sessions_created >= 1, "{progress:#?}");
    assert!(today.checkouts_retired >= 1, "{progress:#?}");
}

/// Under the claim, a path another open session now names keeps the
/// checkout.
#[test]
fn a_path_reopened_by_another_session_is_kept() {
    let (_owner, _storage, mut broker) = fixture();
    let (session, worktree) = closed(&mut broker, "reopened", |_| {});
    // Cleaned, so the path is free for another live registration (the
    // live-worktree index is partial on cleaned rows).
    broker
        .store()
        .set_session_status(session.id, crate::SessionStatus::Cleaned, None)
        .unwrap();
    let current = broker.store_ref().session(session.id).unwrap();
    assert_eq!(broker.reused_path_keep(&current, &worktree, true), None);
    let other = broker.start_worktree("other", None).unwrap();
    broker
        .store()
        .connection()
        .execute(
            "UPDATE sessions SET worktree_path = ?1 WHERE id = ?2",
            rusqlite::params![session.worktree_path, other.id],
        )
        .unwrap();
    assert_eq!(
        broker.reused_path_keep(&current, &worktree, true),
        Some("open_session")
    );
}

/// A folder born after the session closed is not the one it left.
#[test]
fn a_folder_created_after_the_close_is_kept() {
    let (_owner, _storage, mut broker) = fixture();
    let (session, worktree) = closed(&mut broker, "recreated", |_| {});
    let old = crate::clock::epoch_ms() - 10 * 60_000;
    broker
        .store()
        .connection()
        .execute(
            "UPDATE sessions SET created_at = ?1, closed_at = ?2 WHERE id = ?3",
            rusqlite::params![old, old + 1_000, session.id],
        )
        .unwrap();
    let current = broker.store_ref().session(session.id).unwrap();
    assert_eq!(
        broker.reused_path_keep(&current, &worktree, false),
        Some("created_after_close")
    );
}

/// A start holding the folder's reservation keeps it, in the strip pass
/// too (the reservation is asked only under the claim).
#[test]
fn a_held_start_reservation_keeps_the_folder() {
    let (_owner, _storage, mut broker) = fixture();
    let (session, worktree) = closed_with_dependencies(&mut broker, "reserved");
    let name = worktree.file_name().unwrap().to_str().unwrap().to_string();
    // A start in another process holding its real reservation.
    let held = crate::start_reservation::hold_foreign_reservation(
        broker.main_root(),
        &name,
        &worktree,
        &format!("agent/{name}"),
        "base",
    );
    let current = broker.store_ref().session(session.id).unwrap();
    assert_eq!(
        broker.reused_path_keep(&current, &worktree, false),
        Some("start_reserved")
    );

    let report = strip_pass(&broker);

    assert_eq!(
        report.refused.get("start_reserved"),
        Some(&1),
        "{report:#?}"
    );
    assert!(worktree.join("node_modules/left-pad/index.js").exists());
    drop(held);
    assert_eq!(broker.reused_path_keep(&current, &worktree, false), None);
}

/// Record another session at `session`'s path, in `cleanup_state`, with
/// the same times: a path reused by a later task.
fn record_again_at_path(
    broker: &crate::Broker,
    session: &crate::Session,
    cleanup_state: &str,
) -> i64 {
    let connection = broker.store_ref().connection();
    connection
        .execute(
            "INSERT INTO sessions (worktree_path, branch, origin, status, created_at,
                    updated_at, last_activity_at, cleanup_state, closed_at, cleanup_completed_at)
                 SELECT worktree_path, branch || '-again', origin, 'cleaned', created_at,
                    updated_at, last_activity_at, ?2, closed_at, cleanup_completed_at
                 FROM sessions WHERE id = ?1",
            rusqlite::params![session.id, cleanup_state],
        )
        .unwrap();
    connection.last_insert_rowid()
}

/// A folder whose recorded sessions are all cleaned is retired through
/// any of them: no row is kept as superseded by another cleaned one.
#[test]
fn a_path_with_several_cleaned_rows_is_retired() {
    let (_owner, _storage, mut broker) = fixture();
    exclude_node_modules(&broker);
    let (session, worktree) = closed(&mut broker, "reused cleaned", |_| {});
    std::fs::create_dir_all(worktree.join("node_modules/dep")).unwrap();
    std::fs::write(
        worktree.join("node_modules/.modules.yaml"),
        "layoutVersion: 5\n",
    )
    .unwrap();
    broker
        .store()
        .set_session_status(session.id, crate::SessionStatus::Cleaned, None)
        .unwrap();
    let again = record_again_at_path(&broker, &session, "cleaned");
    let first = broker.store_ref().session(session.id).unwrap();
    let second = broker.store_ref().session(again).unwrap();
    assert_eq!(broker.reused_path_keep(&first, &worktree, true), None);
    assert_eq!(broker.reused_path_keep(&second, &worktree, true), None);

    let report = run(&mut broker);

    assert_eq!(report.strip.directories_stripped, 1, "{report:#?}");
    assert_eq!(report.retired_cleaned_leftovers, 1, "{report:#?}");
    assert_eq!(report.kept.get("leftover_superseded"), None, "{report:#?}");
    assert!(retired_away(&worktree));
}

/// A folder that a row outside the strip's list owns (here a later
/// adopted session) is refused from the records, before its tree is
/// walked and without using up one of the pass's checkouts.
#[test]
fn a_strip_refuses_a_superseded_folder_before_walking_it() {
    let (_owner, _storage, mut broker) = fixture();
    exclude_node_modules(&broker);
    let (session, worktree) = closed(&mut broker, "taken over", |_| {});
    std::fs::create_dir_all(worktree.join("node_modules/dep")).unwrap();
    std::fs::write(
        worktree.join("node_modules/.modules.yaml"),
        "layoutVersion: 5\n",
    )
    .unwrap();
    let again = record_again_at_path(&broker, &session, "closed");
    broker
        .store_ref()
        .connection()
        .execute(
            "UPDATE sessions SET origin = 'adopted' WHERE id = ?1",
            [again],
        )
        .unwrap();

    let refused = strip_pass(&broker);

    assert_eq!(
        refused.refused.get("leftover_superseded"),
        Some(&1),
        "{refused:#?}"
    );
    assert_eq!(refused.checkouts_listed, 0, "{refused:#?}");
    assert!(worktree.join("node_modules/dep").is_dir());

    // Nothing is remembered: the owning row gone, the folder is stripped.
    broker
        .store_ref()
        .connection()
        .execute("DELETE FROM sessions WHERE id = ?1", [again])
        .unwrap();
    let stripped = strip_pass(&broker);
    assert_eq!(stripped.directories_stripped, 1, "{stripped:#?}");
}

/// A cleaned row never takes a folder from a closed row at the same
/// path: the closed session owns it and its own judgement (plan and
/// archive) retires it.
#[test]
fn a_path_with_a_closed_row_keeps_the_cleaned_leftover() {
    let (_owner, _storage, mut broker) = fixture();
    let (session, worktree) = closed(&mut broker, "reused closed", |_| {});
    let again = record_again_at_path(&broker, &session, "cleaned");
    let closed_row = broker.store_ref().session(session.id).unwrap();
    let cleaned_row = broker.store_ref().session(again).unwrap();
    assert_eq!(closed_row.cleanup_state, crate::SessionCleanupState::Closed);
    assert_eq!(
        broker.reused_path_keep(&cleaned_row, &worktree, false),
        Some("leftover_superseded")
    );
    assert_eq!(broker.reused_path_keep(&closed_row, &worktree, false), None);

    let report = run(&mut broker);

    assert_eq!(report.retired_clean, 1, "{report:#?}");
    assert_eq!(report.retired_cleaned_leftovers, 0, "{report:#?}");
    assert!(retired_away(&worktree));
    assert!(is_cleaned(&broker, session.id));
}
