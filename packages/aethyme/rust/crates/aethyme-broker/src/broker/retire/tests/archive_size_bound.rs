//! The size bound on recovery archives, and what it removes.

use super::*;

/// New archives go to the pool's volume, in the marked broker-owned
/// directory beside the checkouts; an archive left in host state stays
/// found; an operation archive is never picked for a restore.
#[test]
fn retirement_archives_on_the_pool_and_still_finds_host_state_ones() {
    let (_owner, _storage, mut broker) = fixture();
    let (session, worktree, _) = retired_with_archive(&mut broker, "pool archive");
    let pool_root = broker
        .pool_recovery_archive_root(false)
        .expect("the pool-side archive root exists, identified by its marker");
    let archive = broker
        .newest_recovery_archive(session.id)
        .expect("the archive is found");
    assert!(archive.starts_with(&pool_root), "{}", archive.display());
    assert!(
        pool_root
            .parent()
            .unwrap()
            .join(".aethyme-recovery-archives-root.json")
            .is_file()
    );
    assert_eq!(
        std::fs::canonicalize(pool_root.parent().unwrap().parent().unwrap()).unwrap(),
        std::fs::canonicalize(worktree.parent().unwrap()).unwrap(),
        "beside the checkouts, on the pool's volume"
    );
    // An older archive in host state, and an operation archive.
    let host = broker.recovery_archive_root().unwrap();
    let legacy = host.join(format!("{}-legacy", 990_001));
    std::fs::create_dir_all(&legacy).unwrap();
    std::fs::write(legacy.join(crate::cleanup_resolve::MANIFEST_FILE), "{}").unwrap();
    assert_eq!(broker.newest_recovery_archive(990_001), Some(legacy));
    let operation = pool_root.join(format!("{}-operation-0123456789ab-1", 990_002));
    std::fs::create_dir_all(&operation).unwrap();
    std::fs::write(operation.join(crate::cleanup_resolve::MANIFEST_FILE), "{}").unwrap();
    assert_eq!(broker.newest_recovery_archive(990_002), None);
    assert_eq!(broker.newest_operation_archive(990_002), Some(operation));
}

/// The archive bound never removes an archive its owner kept with
/// `storage keep-archive`.
#[test]
fn the_archive_bound_never_removes_an_archive_its_owner_kept() {
    let (_owner, _storage, mut broker) = fixture();
    let (session, _, _) = retired_with_archive(&mut broker, "kept archive");
    let archive = broker
        .newest_recovery_archive(session.id)
        .expect("the archive");
    std::fs::write(crate::storage_ledger::keep_marker(&archive), "kept\n").unwrap();
    let owned = broker.owned_recovery_archive(&archive).unwrap();
    let refused = broker
        .evict_landed_archive(&owned, Instant::now() + Duration::from_secs(60))
        .unwrap_err();
    assert!(refused.contains("kept by the owner's marker"), "{refused}");
    assert!(
        archive
            .join(crate::cleanup_resolve::MANIFEST_FILE)
            .is_file()
    );
}

/// The bound pass lists, sizes and classifies archives from metadata
/// alone: archives it does not remove are never fully verified, and the
/// archive roots are inspected once per pass, not once per archive.
#[test]
fn the_archive_bound_never_fully_verifies_archives_it_does_not_remove() {
    let (_owner, _storage, mut broker) = fixture();
    for label in ["bound one", "bound two", "bound three"] {
        retired_with_archive(&mut broker, label);
    }
    let recorder = crate::phase_telemetry::Recorder::default();
    let verified_before =
        crate::cleanup_resolve::FULL_ARCHIVE_VERIFICATIONS.with(std::cell::Cell::get);
    let usage = {
        let _installed = crate::phase_telemetry::install(recorder.clone());
        broker.enforce_recovery_archive_bound(Instant::now() + Duration::from_secs(60))
    };
    let verified_after =
        crate::cleanup_resolve::FULL_ARCHIVE_VERIFICATIONS.with(std::cell::Cell::get);
    assert_eq!(
        verified_after, verified_before,
        "no archive the pass keeps is fully verified"
    );
    let pass = &recorder.attachments()["recovery_archive_bound_pass"];
    assert_eq!(pass["listed"], 3, "{pass}");
    assert_eq!(pass["listing_skipped_by_budget"], 0, "{pass}");
    assert_eq!(pass["budget_stops"], 0, "{pass}");
    assert!(!usage.partial, "{usage:?}");
    assert_eq!(usage.pool.archives + usage.host_state.archives, 3);
    let (_, counts) = recorder.totals();
    assert_eq!(
        counts.get("recovery_archive_roots_inspect").copied(),
        Some(1),
        "{counts:?}"
    );
}

/// A pass out of budget stops, says so, and leaves the rest for later;
/// sizes measured by an earlier pass are the cursor the next pass
/// resumes from, so a backlog is measured once, not every run.
#[test]
fn the_archive_bound_respects_its_budget_and_resumes_from_measured_sizes() {
    let (_owner, _storage, mut broker) = fixture();
    for label in ["budget one", "budget two"] {
        retired_with_archive(&mut broker, label);
    }
    // Forget what the worker's own passes measured.
    let host_state = broker.storage_context().host_state_dir.clone().unwrap();
    let repository = broker.main_root().to_string_lossy().into_owned();
    crate::storage_ledger::record_archive_bound_state(
        &host_state,
        &repository,
        &crate::storage_ledger::ArchiveBoundState::default(),
    )
    .unwrap();

    // Out of budget before it starts: nothing listed, nothing walked.
    let recorder = crate::phase_telemetry::Recorder::default();
    let usage = {
        let _installed = crate::phase_telemetry::install(recorder.clone());
        broker.enforce_recovery_archive_bound(Instant::now())
    };
    assert!(usage.partial, "{usage:?}");
    let pass = &recorder.attachments()["recovery_archive_bound_pass"];
    assert_eq!(pass["listed"], 0, "{pass}");
    assert_eq!(pass["listing_skipped_by_budget"], 2, "{pass}");
    assert_eq!(pass["size_measured"], 0, "{pass}");
    assert_eq!(pass["budget_stops"], 1, "{pass}");

    // With budget: both measured and recorded.
    let recorder = crate::phase_telemetry::Recorder::default();
    let usage = {
        let _installed = crate::phase_telemetry::install(recorder.clone());
        broker.enforce_recovery_archive_bound(Instant::now() + Duration::from_secs(60))
    };
    assert!(!usage.partial, "{usage:?}");
    let pass = &recorder.attachments()["recovery_archive_bound_pass"];
    assert_eq!(pass["size_measured"], 2, "{pass}");
    assert_eq!(
        crate::storage_ledger::archive_bound_state(&host_state, &repository)
            .sizes
            .len(),
        2
    );

    // The next pass resumes from them: nothing is walked again.
    let recorder = crate::phase_telemetry::Recorder::default();
    let again = {
        let _installed = crate::phase_telemetry::install(recorder.clone());
        broker.enforce_recovery_archive_bound(Instant::now() + Duration::from_secs(60))
    };
    let pass = &recorder.attachments()["recovery_archive_bound_pass"];
    assert_eq!(pass["size_measured"], 0, "{pass}");
    assert_eq!(pass["size_cached"], 2, "{pass}");
    assert_eq!(
        again.pool.bytes + again.host_state.bytes,
        usage.pool.bytes + usage.host_state.bytes
    );
}

/// Over the bound, the pass removes landed archives, fully proving
/// exactly the archives it removes and no other.
#[test]
fn an_over_bound_pass_fully_proves_exactly_the_archives_it_removes() {
    let (_owner, _storage, mut broker) = fixture();
    let first = retired_then_landed(&mut broker, "evict one");
    let second = retired_then_landed(&mut broker, "evict two");
    retired_with_archive(&mut broker, "keeps unique work");
    let before = full_proofs();
    let (usage, pass) = bound_pass(&broker, 30, 0);
    assert_eq!(usage.evicted, 2, "{usage:?} {pass}");
    assert_eq!(full_proofs() - before, usage.evicted, "{pass}");
    assert_eq!(pass["proofs"], 2, "{pass}");
    assert!(!first.exists() && !second.exists());
    // The archive holding unique work stays, and is named.
    assert!(usage.over_bound, "{usage:?}");
    assert_eq!(usage.unique_kept_over_bound, 1, "{usage:?}");
}

/// An archive whose manifest says landed but whose content changed is
/// never removed by the bound: the full proof refuses it, and later
/// passes rotate past it instead of proving it again every run.
#[test]
fn the_bound_never_removes_an_archive_whose_content_was_altered() {
    let (_owner, _storage, mut broker) = fixture();
    let archive = retired_then_landed(&mut broker, "altered");
    std::fs::write(archive.join("added-after.txt"), "not in the manifest\n").unwrap();
    let before = full_proofs();
    let (usage, pass) = bound_pass(&broker, 30, 0);
    assert_eq!(usage.evicted, 0, "{usage:?} {pass}");
    assert_eq!(pass["proof_failures"], 1, "{pass}");
    assert_eq!(full_proofs() - before, 1);
    assert!(
        archive
            .join(crate::cleanup_resolve::MANIFEST_FILE)
            .is_file()
    );
    assert!(archive.join("added-after.txt").is_file());
    // The next pass passes over it until its retry is due.
    let (again, pass) = bound_pass(&broker, 30, 0);
    assert_eq!(again.evicted, 0, "{pass}");
    assert_eq!(pass["proofs"], 0, "{pass}");
    assert_eq!(pass["proof_deferred_skipped"], 1, "{pass}");
    assert!(archive.join("added-after.txt").is_file());
}

/// A removal proof that runs out of budget leaves its archive intact,
/// does not hold back the archives behind it, is passed over by the
/// next pass, and is retried first with a fresh budget once due.
#[test]
fn a_proof_out_of_budget_is_rotated_past_and_retried_later() {
    let (_owner, _storage, mut broker) = fixture();
    let older = retired_then_landed(&mut broker, "proof times out");
    let newer = retired_then_landed(&mut broker, "proof behind it");
    crate::broker::archive_bound::EXPIRED_PROOFS_FOR_TEST.with(|left| left.set(1));
    let (usage, pass) = bound_pass(&broker, 30, 0);
    crate::broker::archive_bound::EXPIRED_PROOFS_FOR_TEST.with(|left| left.set(0));
    assert_eq!(pass["proof_timeouts"], 1, "{pass}");
    assert_eq!(usage.evicted, 1, "{usage:?} {pass}");
    assert!(
        older.join(crate::cleanup_resolve::MANIFEST_FILE).is_file(),
        "the archive whose proof timed out is intact"
    );
    assert!(!newer.exists(), "the archive behind it was still removed");
    // Not due yet: passed over.
    let (again, pass) = bound_pass(&broker, 30, 0);
    assert_eq!(again.evicted, 0, "{pass}");
    assert_eq!(pass["proof_deferred_skipped"], 1, "{pass}");
    assert!(older.join(crate::cleanup_resolve::MANIFEST_FILE).is_file());
    // Due: retried first, with a fresh budget, and removed.
    let (later, pass) = bound_pass(&broker, 30, 2 * 60 * 60 * 1_000);
    assert_eq!(pass["proof_retries"], 1, "{pass}");
    assert_eq!(later.evicted, 1, "{later:?} {pass}");
    assert!(!older.exists());
}

/// A partial pass counts an archive it cannot vouch for, and did not
/// reach or could not walk, with its last measured size: the total is
/// whole and known. Reached with budget, it is walked afresh. Mutations
/// caught: not carrying its size, taking it instead of a new walk.
#[test]
fn an_unwalked_unowned_archive_counts_with_its_last_size() {
    let (_owner, _storage, mut broker) = fixture();
    for label in ["carry one", "carry two"] {
        retired_with_archive(&mut broker, label);
    }
    let unowned = unowned_archive(&broker);
    let (host_state, repository) = forget_archive_bound_state(&broker);
    let (complete, pass) = interrupted_pass(&broker, None, None);
    assert!(!complete.partial && complete.total_known, "{pass}");
    assert_eq!(pass["total_from_earlier_sizes"], false, "{pass}");
    assert_eq!(archive_bytes(&complete).0, 3);

    // It grew, but its walk runs out of budget: the last size counts.
    std::fs::write(unowned.join("more"), vec![0_u8; 500]).unwrap();
    let (fell_back, pass) = interrupted_pass(&broker, None, Some(0));
    assert!(fell_back.partial && fell_back.total_known, "{pass}");
    assert_eq!(pass["walk_fell_back"], 1, "{pass}");
    assert_eq!(pass["size_unknown"], 0, "{pass}");
    assert_eq!(archive_bytes(&fell_back), archive_bytes(&complete));

    // Reached with budget (the first listed): walked afresh, and the
    // two not reached count from their sizes.
    let (walked, pass) = interrupted_pass(&broker, Some(1), None);
    assert!(walked.partial && walked.total_known, "{pass}");
    assert_eq!(pass["size_measured"], 1, "{pass}");
    assert_eq!(pass["counted_from_earlier_size"], 2, "{pass}");
    assert_eq!(pass["total_from_earlier_sizes"], true, "{pass}");
    assert_eq!(
        archive_bytes(&walked),
        (3, archive_bytes(&complete).1 + 500)
    );

    // The listing resumes after it: not reached, its new size counts,
    // and the cursor moves on every pass.
    let cursor =
        || crate::storage_ledger::archive_bound_state(&host_state, &repository).listing_cursor;
    let before = cursor();
    let (resumed, pass) = interrupted_pass(&broker, Some(1), None);
    assert!(resumed.partial && resumed.total_known, "{pass}");
    assert_eq!(pass["counted_from_earlier_size"], 2, "{pass}");
    assert_eq!(archive_bytes(&resumed), archive_bytes(&walked));
    assert_ne!(cursor(), before);

    // Gone: no longer counted, from any size.
    std::fs::remove_dir_all(&unowned).unwrap();
    let (gone, pass) = interrupted_pass(&broker, Some(1), None);
    assert!(gone.total_known, "{pass}");
    assert_eq!(archive_bytes(&gone).0, 2, "{pass}");
    assert!(
        crate::storage_ledger::archive_bound_state(&host_state, &repository)
            .unowned_sizes
            .is_empty()
    );
}
