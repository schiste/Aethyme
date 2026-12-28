//! Rows of the trash: confirming, rebinding and dropping them.

use super::*;

/// Rows whose trash directory's parent vanished (a temporary directory a
/// reboot cleared) are dropped: nothing is left to delete.
#[test]
fn rows_of_a_vanished_trash_are_dropped() {
    let (owner, _storage, broker) = fixture();
    let pool = owner.path().join("vanishing-pool");
    std::fs::create_dir_all(&pool).unwrap();
    let trash = crate::checkout_trash::open_trash(&pool).unwrap();
    let trash_dir = trash.path().to_path_buf();
    drop(trash);
    broker
        .record_checkout_trash_row(
            &trash_dir,
            &crate::checkout_trash::new_entry_name(7),
            crate::checkout_trash::TrashRow {
                device: 1,
                inode: 2,
                session_id: 7,
                failures: 0,
                pending: false,
                creator_pid: 0,
                creator_started_ms: 0,
                stripped: true,
                scratch: false,
                verification: true,
                identity_mismatch: None,
                environments_pending: false,
            },
        )
        .unwrap();
    std::fs::remove_dir_all(&pool).unwrap();
    let lock = owner.path().join(crate::checkout_trash::DELETER_LOCK_FILE);
    let drained = broker
        .drain_checkout_trash_with_lock(Some(&lock), Instant::now() + Duration::from_secs(600));
    assert_eq!(drained.vanished_rows_dropped, 1, "{drained:?}");
    assert!(
        broker
            .checkout_trash_rows()
            .values()
            .all(std::collections::BTreeMap::is_empty),
        "{:?}",
        broker.checkout_trash_rows()
    );
}

/// A pending row nothing could confirm (its mover's start time unknown)
/// is confirmed by the explicit gc path once a day old, when its entry
/// still matches and no open session uses the path; then it is drained.
#[test]
fn gc_confirms_a_stale_unconfirmable_trash_row() {
    let (_owner, _storage, mut broker) = fixture();
    let (session, worktree) = closed(&mut broker, "unconfirmable", |_| {});
    let pool = worktree.parent().unwrap().to_path_buf();
    let common = broker.main_git_common_dir().unwrap();
    let repo = crate::git::GitRepo::discover(broker.main_root()).unwrap();
    let mut pending = None;
    let trashed = crate::checkout_trash::move_worktree_to_trash(
        &repo,
        &common,
        &pool,
        &worktree,
        session.id,
        &mut |_, _, row| {
            pending = Some(row);
            Ok(())
        },
    )
    .unwrap();
    let mut row = pending.unwrap();
    row.creator_started_ms = 0;
    let old = format!("0000000000001-{}-1-1", session.id);
    std::fs::rename(trashed.path(), trashed.trash_dir.join(&old)).unwrap();
    broker
        .record_checkout_trash_row(&trashed.trash_dir, &old, row)
        .unwrap();

    let report = broker.drain_checkout_trash(Instant::now() + Duration::from_secs(600));
    assert_eq!(report.stale_pending, vec![old.clone()], "{report:?}");
    assert_eq!(report.entries_removed, 0);

    assert_eq!(broker.confirm_stale_pending_trash_rows(), 1);
    let report = broker.drain_checkout_trash(Instant::now() + Duration::from_secs(600));
    assert_eq!(report.entries_removed, 1, "{report:?}");
}

/// Move a new closed session's checkout into the trash and record its
/// confirmed row as `change` leaves it; returns the entry name and the
/// trash directory.
fn confirmed_trash_entry(
    broker: &mut crate::Broker,
    label: &str,
    change: impl FnOnce(&mut crate::checkout_trash::TrashRow),
) -> (String, PathBuf) {
    let (session, worktree) = closed(broker, label, |_| {});
    let pool = worktree.parent().unwrap().to_path_buf();
    let common = broker.main_git_common_dir().unwrap();
    let repo = crate::git::GitRepo::discover(broker.main_root()).unwrap();
    let trashed = crate::checkout_trash::move_worktree_to_trash(
        &repo,
        &common,
        &pool,
        &worktree,
        session.id,
        &mut |_, _, _| Ok(()),
    )
    .unwrap();
    let mut row = trashed.row;
    assert!(!row.pending);
    change(&mut row);
    broker
        .record_checkout_trash_row(&trashed.trash_dir, &trashed.entry, row)
        .unwrap();
    (trashed.entry.clone(), trashed.trash_dir.clone())
}

/// The sweep looks at confirmed rows too. One whose entry is gone from
/// its present, marked trash on the recorded device is dropped. One
/// whose entry exists with another identity (here another inode on the
/// recorded device: another directory, never a remount) is marked: it
/// leaves the deletable backlog, is reported in the sweep, the drain and
/// `broker status`, and is never deleted. Once it matches again the mark
/// is cleared and it is deleted as usual.
#[test]
fn the_sweep_drops_a_missing_confirmed_row_and_holds_back_a_changed_one() {
    let (_owner, _storage, mut broker) = fixture();
    let (gone, trash) = confirmed_trash_entry(&mut broker, "confirmed-gone", |_| {});
    std::fs::remove_dir_all(trash.join(&gone)).unwrap();
    let (changed, _) = confirmed_trash_entry(&mut broker, "confirmed-changed", |row| {
        row.inode = row.inode.wrapping_add(1);
    });
    assert_eq!(broker.checkout_trash_backlog_summary().deletable, 2);

    let report = broker.gc_sweep_artifacts().unwrap();
    let trash_report = report.checkout_trash;
    assert_eq!(
        trash_report.confirmed_dropped_missing_this_pass, 1,
        "{trash_report:?}"
    );
    assert_eq!(trash_report.identity_changed, 1, "{trash_report:?}");
    assert_eq!(trash_report.identity_changed_inode, 1, "{trash_report:?}");
    assert_eq!(trash_report.rebound_this_pass, 0, "{trash_report:?}");
    assert_eq!(trash_report.deletable, 0, "{trash_report:?}");
    assert_eq!(trash_report.held_back(), 1, "{trash_report:?}");
    assert!(row_of(&broker, &gone).is_none(), "nothing left to delete");
    assert_eq!(
        row_of(&broker, &changed).unwrap().identity_mismatch,
        Some(crate::checkout_trash::IdentityMismatch::InodeChanged)
    );
    assert!(trash.join(&changed).exists(), "the sweep deletes nothing");

    let view = broker.status(crate::clock::epoch_ms()).unwrap();
    let advice = view
        .advice
        .iter()
        .find(|advice| advice.id == "cleanup.trash-identity-changed")
        .expect("status names the held-back entry");
    assert!(advice.evidence[0].ends_with(&format!("{changed}: inode_changed")));

    let drained = broker.drain_checkout_trash(Instant::now() + Duration::from_secs(600));
    assert_eq!(drained.entries_removed, 0, "{drained:?}");
    assert_eq!(drained.identity_changed, 1, "{drained:?}");
    assert_eq!(drained.unrecognized, 0, "{drained:?}");
    assert!(trash.join(&changed).exists(), "never deleted");

    // The record is put right: it matches again.
    broker
        .update_meta_json(
            CHECKOUT_RETIREMENT_TRASH_ROWS_KEY,
            |rows: &mut crate::checkout_trash::TrashRows| {
                let row = rows.get_mut(&trash).unwrap().get_mut(&changed).unwrap();
                row.inode = row.inode.wrapping_sub(1);
            },
        )
        .unwrap();
    let report = broker.gc_sweep_artifacts().unwrap();
    assert_eq!(report.checkout_trash.identity_changed, 0, "{report:?}");
    assert_eq!(report.checkout_trash.deletable, 1, "{report:?}");
    let drained = broker.drain_checkout_trash(Instant::now() + Duration::from_secs(600));
    assert_eq!(drained.entries_removed, 1, "{drained:?}");
}

/// After a remount every directory on the volume has a new device
/// number while inodes stay, so every row of the trash records the one
/// old device. The sweep rebinds the confirmed row and the pending row
/// (only the device changes: the pending row stays pending), deletes
/// nothing, and the paced deleter then deletes the confirmed entry
/// through its usual checks. The pending entry is left until its own
/// proofs confirm it on a later pass.
#[test]
fn the_sweep_rebinds_confirmed_and_pending_rows_after_a_remount() {
    let (_owner, _storage, mut broker) = fixture();
    let (confirmed, trash) = confirmed_trash_entry(&mut broker, "remount-confirmed", |_| {});
    let (_session, pending, pending_trash) =
        stale_unconfirmable_trash_entry(&mut broker, "remount-pending");
    assert_eq!(trash, pending_trash, "one trash holds both");
    let device = row_of(&broker, &confirmed).unwrap().device;
    assert_eq!(row_of(&broker, &pending).unwrap().device, device);
    broker
        .update_meta_json(
            CHECKOUT_RETIREMENT_TRASH_ROWS_KEY,
            |rows: &mut crate::checkout_trash::TrashRows| {
                for row in rows.get_mut(&trash).unwrap().values_mut() {
                    row.device = row.device.wrapping_add(1000);
                }
            },
        )
        .unwrap();

    let report = broker.gc_sweep_artifacts().unwrap();
    let trash_report = report.checkout_trash;
    assert_eq!(trash_report.rebound_this_pass, 2, "{trash_report:?}");
    assert_eq!(trash_report.rebind_refused_this_pass, 0, "{trash_report:?}");
    assert_eq!(
        trash_report.confirmed_this_pass, 0,
        "a rebind confirms nothing: {trash_report:?}"
    );
    assert_eq!(trash_report.identity_changed, 0, "{trash_report:?}");
    assert_eq!(trash_report.deletable, 1, "{trash_report:?}");
    let rebound = row_of(&broker, &confirmed).unwrap();
    assert_eq!((rebound.device, rebound.identity_mismatch), (device, None));
    let rebound_pending = row_of(&broker, &pending).unwrap();
    assert!(rebound_pending.pending, "{rebound_pending:?}");
    assert_eq!(rebound_pending.device, device);
    assert!(trash.join(&confirmed).exists(), "the sweep deletes nothing");
    assert!(trash.join(&pending).exists(), "the sweep deletes nothing");

    let drained = broker.drain_checkout_trash(Instant::now() + Duration::from_secs(600));
    assert_eq!(drained.entries_removed, 1, "{drained:?}");
    assert_eq!(drained.rebind.rebound, 0, "already rebound: {drained:?}");
    assert!(!trash.join(&confirmed).exists());
    assert!(
        trash.join(&pending).exists(),
        "a pending row waits for its own confirmation"
    );

    let report = broker.gc_sweep_artifacts().unwrap();
    assert_eq!(report.checkout_trash.confirmed_this_pass, 1, "{report:?}");
    assert_eq!(report.checkout_trash.rebound_this_pass, 0, "{report:?}");
}

/// A row recorded under a directory that is not named as the trash
/// concludes nothing: the sweep neither drops nor confirms it.
#[test]
fn the_sweep_concludes_nothing_under_another_directory_name() {
    let (_owner, _storage, mut broker) = fixture();
    let (_session, old, trash) = stale_unconfirmable_trash_entry(&mut broker, "renamed-dir");
    // Recorded on another device too, as after a remount: a directory
    // not named as the trash still concludes nothing and counts no
    // rebind refusal.
    let row = crate::checkout_trash::TrashRow {
        device: row_of(&broker, &old).unwrap().device.wrapping_add(1000),
        ..row_of(&broker, &old).unwrap()
    };
    let elsewhere = trash.with_file_name("not-the-trash");
    broker
        .update_meta_json(
            CHECKOUT_RETIREMENT_TRASH_ROWS_KEY,
            |rows: &mut crate::checkout_trash::TrashRows| {
                rows.clear();
                rows.entry(elsewhere.clone())
                    .or_default()
                    .insert(old.clone(), row);
            },
        )
        .unwrap();
    let reconcile = broker.reconcile_stale_pending_trash_rows();
    assert_eq!(reconcile.confirmed, 0, "{reconcile:?}");
    assert_eq!(reconcile.dropped_missing, 0, "{reconcile:?}");
    assert_eq!(reconcile.trash_unavailable, 1, "{reconcile:?}");
    assert_eq!(
        (reconcile.rebound, reconcile.rebind_refused),
        (0, 0),
        "{reconcile:?}"
    );
    assert_eq!(row_of(&broker, &old), Some(row), "untouched");
}

/// The explicit sweep, which is also the scheduled GC service's tick,
/// confirms a stale unconfirmable entry under the same proofs as
/// `gc apply`, reports the trash it leaves, and deletes nothing itself:
/// the paced deleter removes the entry afterwards.
#[test]
fn the_explicit_sweep_confirms_a_stale_unconfirmable_trash_row() {
    let (_owner, _storage, mut broker) = fixture();
    let (_session, old, _) = stale_unconfirmable_trash_entry(&mut broker, "sweep-confirms");
    let before = broker.checkout_trash_backlog_summary();
    assert_eq!(
        (
            before.recorded,
            before.deletable,
            before.pending,
            before.stale_pending
        ),
        (1, 0, 1, 1),
        "{before:?}"
    );

    let report = broker.gc_sweep_artifacts().unwrap();
    assert_eq!(report.checkout_trash.confirmed_this_pass, 1, "{report:?}");
    assert_eq!(report.checkout_trash.pending, 0, "{report:?}");
    assert_eq!(report.checkout_trash.deletable, 1, "{report:?}");
    assert!(
        row_of(&broker, &old).is_some_and(|row| !row.pending),
        "the sweep confirms; it does not delete"
    );

    let drained = broker.drain_checkout_trash(Instant::now() + Duration::from_secs(600));
    assert_eq!(drained.entries_removed, 1, "{drained:?}");
}

/// An entry whose session is open again fails the proofs: the sweep
/// leaves it unconfirmed and reports why.
#[test]
fn the_explicit_sweep_leaves_an_entry_of_an_open_session_unconfirmed() {
    let (_owner, _storage, mut broker) = fixture();
    let (session, old, _) = stale_unconfirmable_trash_entry(&mut broker, "sweep-keeps");
    broker
        .store()
        .connection()
        .execute(
            "UPDATE sessions SET cleanup_state = 'open' WHERE id = ?1",
            [session.id],
        )
        .unwrap();

    let report = broker.gc_sweep_artifacts().unwrap();
    assert_eq!(report.checkout_trash.confirmed_this_pass, 0, "{report:?}");
    assert_eq!(report.checkout_trash.kept_session_in_use, 1, "{report:?}");
    assert_eq!(report.checkout_trash.stale_pending, 1, "{report:?}");
    assert_eq!(report.checkout_trash.deletable, 0, "{report:?}");
    assert!(row_of(&broker, &old).is_some_and(|row| row.pending));
}

/// Another open session at the trashed session's path also keeps it.
#[test]
fn the_explicit_sweep_keeps_an_entry_whose_path_another_open_session_uses() {
    let (_owner, _storage, mut broker) = fixture();
    let (session, old, _) = stale_unconfirmable_trash_entry(&mut broker, "path-reused");
    let other = broker.start_worktree("path-user", None).unwrap();
    broker
        .store()
        .connection()
        .execute(
            "UPDATE sessions SET worktree_path = ?1 WHERE id = ?2",
            rusqlite::params![session.worktree_path, other.id],
        )
        .unwrap();

    let report = broker.gc_sweep_artifacts().unwrap();
    assert_eq!(report.checkout_trash.confirmed_this_pass, 0, "{report:?}");
    assert_eq!(report.checkout_trash.kept_session_in_use, 1, "{report:?}");
    assert!(row_of(&broker, &old).is_some_and(|row| row.pending));
}

/// An entry younger than a day stays pending, and so does a row whose
/// mover start time is known (the process table confirms those).
#[test]
fn the_explicit_sweep_keeps_young_rows_and_rows_with_a_known_mover() {
    let (_owner, _storage, mut broker) = fixture();
    let now = crate::clock::epoch_ms();
    let (_, young, _) = pending_trash_entry(&mut broker, "young", now, 0);
    let (_, known, _) = pending_trash_entry(&mut broker, "known-mover", 1, 12_345);

    let report = broker.gc_sweep_artifacts().unwrap();
    assert_eq!(report.checkout_trash.confirmed_this_pass, 0, "{report:?}");
    assert_eq!(report.checkout_trash.kept_too_young, 1, "{report:?}");
    assert!(row_of(&broker, &young).is_some_and(|row| row.pending));
    assert!(row_of(&broker, &known).is_some_and(|row| row.pending));
}

/// Something else under the entry's name (another directory, a file, a
/// symbolic link) keeps the row pending.
#[test]
fn the_explicit_sweep_keeps_an_entry_whose_identity_changed() {
    let (_owner, _storage, mut broker) = fixture();
    let mut names = Vec::new();
    for (index, replacement) in ["directory", "file", "symlink"].into_iter().enumerate() {
        let (_, name, trash) =
            stale_unconfirmable_trash_entry(&mut broker, &format!("replaced-{index}"));
        let entry = trash.join(&name);
        // The replacement directory is made before the entry goes, so
        // it can never reuse the entry's inode (ext4 hands a freed
        // inode straight back, which made this a same-identity entry).
        let replacement_dir = trash.with_file_name(format!("replacement-{index}"));
        if replacement == "directory" {
            std::fs::create_dir(&replacement_dir).unwrap();
        }
        std::fs::remove_dir_all(&entry).unwrap();
        match replacement {
            "directory" => std::fs::rename(&replacement_dir, &entry).unwrap(),
            "file" => std::fs::write(&entry, b"not the checkout").unwrap(),
            _ => std::os::unix::fs::symlink(trash.parent().unwrap(), &entry).unwrap(),
        }
        names.push(name);
    }

    let report = broker.gc_sweep_artifacts().unwrap();
    assert_eq!(report.checkout_trash.confirmed_this_pass, 0, "{report:?}");
    assert_eq!(report.checkout_trash.kept_identity_changed, 3, "{report:?}");
    assert_eq!(report.checkout_trash.dropped_missing_this_pass, 0);
    for name in names {
        assert!(row_of(&broker, &name).is_some_and(|row| row.pending));
    }
}

/// A row whose entry does not exist is dropped only when its trash is
/// present; with the trash gone (an unmounted volume) it is kept.
#[test]
fn a_phantom_row_is_dropped_only_from_a_present_trash() {
    let (_owner, _storage, mut broker) = fixture();
    let (_, phantom, trash) = stale_unconfirmable_trash_entry(&mut broker, "phantom");
    std::fs::remove_dir_all(trash.join(&phantom)).unwrap();
    let away = trash.with_file_name("trash-away-for-test");
    std::fs::rename(&trash, &away).unwrap();

    let report = broker.gc_sweep_artifacts().unwrap();
    assert_eq!(
        report.checkout_trash.kept_trash_unavailable, 1,
        "{report:?}"
    );
    assert_eq!(report.checkout_trash.dropped_missing_this_pass, 0);
    assert!(row_of(&broker, &phantom).is_some());
    // Later steps of the sweep may create an empty trash; put the
    // recorded one back in its place.
    if trash.exists() {
        std::fs::remove_dir_all(&trash).unwrap();
    }
    std::fs::rename(&away, &trash).unwrap();
    let report = broker.gc_sweep_artifacts().unwrap();
    assert_eq!(
        report.checkout_trash.dropped_missing_this_pass, 1,
        "{report:?}"
    );
    assert!(row_of(&broker, &phantom).is_none());
}
