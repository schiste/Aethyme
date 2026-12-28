//! Verification slots moved to the trash and reused.

use super::*;

/// Submit's verification slot goes into the trash with one rename: the
/// path is free for the next submit at once, the row is `stripped` (not
/// the session's checkout), and the paced deleter removes it.
#[test]
fn a_verification_slot_is_moved_into_the_trash() {
    let (owner, _storage, mut broker) = fixture();
    let session = broker.start_worktree("submitting", None).unwrap();
    let main = broker.main_root().to_path_buf();
    let head = broker.repo_handle().head_commit().unwrap();
    let mut slot =
        crate::verification::ExactTreeVerificationSlot::acquire(&main, "merge-sim").unwrap();
    let checkout = slot.materialize(broker.repo_handle(), &head).unwrap();
    std::fs::write(checkout.root().join("gate-output.log"), "built\n").unwrap();
    let path = slot.path().to_path_buf();

    assert!(broker.trash_verification_slot_with_temporary_root(
        &path,
        session.id,
        Path::new("/no-such-temporary-root")
    ));
    assert!(!path.exists(), "the slot's path is free at once");
    let rows = broker
        .checkout_trash_rows()
        .into_values()
        .flat_map(|entries| entries.into_values())
        .collect::<Vec<_>>();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!(rows[0].stripped && !rows[0].pending && rows[0].session_id == session.id);
    assert!(
        !broker.checkout_in_trash(session.id),
        "a verification slot is never the session's checkout"
    );
    // The slot materializes again at the same path.
    slot.cleanup();
    let again = slot.materialize(broker.repo_handle(), &head).unwrap();
    assert!(again.root().join("base.txt").exists());
    slot.cleanup();

    let lock = owner.path().join(crate::checkout_trash::DELETER_LOCK_FILE);
    let drained = broker
        .drain_checkout_trash_with_lock(Some(&lock), Instant::now() + Duration::from_secs(600));
    assert_eq!(drained.entries_removed, 1, "{drained:?}");
}

/// A slot the gates give back while they wait goes into the trash with
/// one rename and its trash row, through the same path as a submit's
/// final slot, and the gate's re-acquire then materializes the same
/// commit at that slot path again.
#[test]
fn a_slot_handed_back_by_the_gates_is_trashed_and_taken_again_in_place() {
    use crate::gates::VerificationSlotHandoff as _;
    let (_owner, _storage, mut broker) = fixture();
    let session = broker.start_worktree("handing a slot back", None).unwrap();
    let main = broker.main_root().to_path_buf();
    let head = broker.repo_handle().head_commit().unwrap();
    let plan = crate::verification::default_worktree_root_plan(&main);
    let mut slot = crate::verification::ExactTreeVerificationSlot::acquire_pooled_until(
        &main,
        "handoff-trash",
        1,
        &plan,
        Duration::MAX,
        &mut |_, _| false,
    )
    .unwrap();
    let checkout = slot
        .as_mut()
        .unwrap()
        .materialize(broker.repo_handle(), &head)
        .unwrap();
    std::fs::write(checkout.root().join("gate-output.log"), "built\n").unwrap();
    let path = slot.as_ref().unwrap().path().to_path_buf();
    let canonical = path.canonicalize().unwrap();
    let trash = broker.verification_slot_trasher_with_temporary_root(
        session.id,
        PathBuf::from("/no-such-temporary-root"),
    );
    let handoff = crate::verification::PooledSlotHandoff::new(
        &mut slot,
        &main,
        "handoff-trash",
        1,
        &plan,
        &head,
        None,
    )
    .with_trash(&trash);

    handoff.release(broker.store_ref());
    assert!(
        !path.exists(),
        "the released slot's checkout was not moved away"
    );
    let rows = broker
        .checkout_trash_rows()
        .into_values()
        .flat_map(|entries| entries.into_values())
        .collect::<Vec<_>>();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!(rows[0].stripped && !rows[0].pending && rows[0].session_id == session.id);

    let again = handoff
        .reacquire(&mut || {})
        .unwrap()
        .expect("the only slot was free again");
    assert_eq!(again.root().canonicalize().unwrap(), canonical);
    assert!(again.root().join("base.txt").exists());
    assert!(
        !again.root().join("gate-output.log").exists(),
        "the re-acquired checkout kept the released one's output"
    );
    assert_eq!(handoff.counts(), (1, 1));
    assert!(slot.is_some(), "the slot taken again is the caller's");
}

/// Two submits in a row reuse one slot path, each moving it into the
/// trash; a slot directory deleted behind the broker's back (its Git
/// registration left) still materializes again; a slot in the
/// temporary-directory fallback keeps Git's removal.
#[test]
fn verification_slots_are_reused_across_trash_moves_and_leftovers() {
    let (owner, _storage, mut broker) = fixture();
    let session = broker.start_worktree("submitting twice", None).unwrap();
    let main = broker.main_root().to_path_buf();
    let head = broker.repo_handle().head_commit().unwrap();
    let mut slot =
        crate::verification::ExactTreeVerificationSlot::acquire(&main, "merge-sim").unwrap();
    let path = slot.path().to_path_buf();
    for _ in 0..2 {
        slot.materialize(broker.repo_handle(), &head).unwrap();
        assert!(broker.trash_verification_slot_with_temporary_root(
            &path,
            session.id,
            Path::new("/no-such-temporary-root")
        ));
        assert!(!path.exists());
    }
    let rows = broker
        .checkout_trash_rows()
        .into_values()
        .flat_map(|entries| entries.into_values())
        .collect::<Vec<_>>();
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert!(rows.iter().all(|row| row.verification && row.stripped));

    // The leftover after a failed registration removal: the directory
    // is gone, Git still lists it.
    slot.materialize(broker.repo_handle(), &head).unwrap();
    std::fs::remove_dir_all(&path).unwrap();
    let again = slot.materialize(broker.repo_handle(), &head).unwrap();
    assert!(again.root().join("base.txt").exists());
    slot.cleanup();

    let lock = owner.path().join(crate::checkout_trash::DELETER_LOCK_FILE);
    let drained = broker
        .drain_checkout_trash_with_lock(Some(&lock), Instant::now() + Duration::from_secs(600));
    assert_eq!(drained.entries_removed, 2, "{drained:?}");
    assert_eq!(drained.verification_entries_removed, 2);
    assert_eq!(
        (drained.stripped_entries_removed, drained.stripped_bytes),
        (0, 0),
        "verification slots never count as strip"
    );

    // The slot fixtures here live in the temporary fallback themselves:
    // the public entry point keeps Git's removal for them.
    slot.materialize(broker.repo_handle(), &head).unwrap();
    let in_temporary =
        slot_is_under_temporary_root(&path, &std::env::temp_dir().join("aethyme-run"));
    assert_eq!(
        !broker.trash_verification_slot(&path, session.id),
        in_temporary
    );
    let elsewhere = std::env::temp_dir().join("aethyme-run/key/merge-sim/slot");
    assert!(!broker.trash_verification_slot(&elsewhere, session.id));
    slot.cleanup();
}
