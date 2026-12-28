//! Abandoning a journal and forgetting its archive.

use super::*;

#[test]
fn gc_journal_archive_budget_has_literal_count_and_byte_boundaries() {
    assert!(gc_journal_archive_budget_admits(31, 0, 67_108_864));
    assert!(!gc_journal_archive_budget_admits(32, 0, 0));
    assert!(!gc_journal_archive_budget_admits(31, 67_108_864, 1));
    assert!(!gc_journal_archive_budget_admits(0, 0, 67_108_865));
}

#[test]
fn gc_journal_archive_scans_have_literal_64_65_entry_boundary() {
    // Archive inventory, temporary cleanup, and hardlink recovery share
    // this predicate so each directory scan stops after the same bound.
    assert!(gc_journal_archive_directory_scan_has_budget(64));
    assert!(!gc_journal_archive_directory_scan_has_budget(65));
}

#[test]
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn gc_abandon_wrong_digest_preserves_the_pending_journal_without_archive() {
    let (_fixture, mut broker, root, digest) = registered_orphan_fixture();
    let journal_path = broker.main_root().join(".aethyme/gc-journal.json");
    let original = std::fs::read(&journal_path).unwrap();
    let wrong_digest = if digest.starts_with('a') {
        "b".repeat(64)
    } else {
        "a".repeat(64)
    };

    let error = broker.gc_abandon_pending(&wrong_digest).unwrap_err();
    assert!(matches!(
        error,
        BrokerOpError::GcAbandonConfirmationMismatch { .. }
    ));
    assert_eq!(std::fs::read(&journal_path).unwrap(), original);
    assert!(
        !broker
            .main_root()
            .join(".aethyme/gc-journal-archives")
            .exists()
    );
    assert!(root.join("retained.txt").is_file());
}

#[test]
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn gc_abandon_refuses_a_mismatched_archive_collision_without_clearing_journal() {
    use std::os::unix::fs::PermissionsExt;

    let (_fixture, mut broker, root, digest) = registered_orphan_fixture();
    let journal_path = broker.main_root().join(".aethyme/gc-journal.json");
    let original = std::fs::read(&journal_path).unwrap();
    let state_directory = broker.main_root().join(".aethyme");
    let state_identity = gc_state_directory_identity(&state_directory).unwrap();
    let (archive_directory, _) =
        ensure_gc_journal_archive_directory(&state_directory, state_identity).unwrap();
    let archive_path = archive_directory.join(format!(
        "{GC_JOURNAL_ARCHIVE_PREFIX}{digest}{GC_JOURNAL_ARCHIVE_SUFFIX}"
    ));
    std::fs::write(&archive_path, b"different journal bytes").unwrap();
    std::fs::set_permissions(&archive_path, std::fs::Permissions::from_mode(0o600)).unwrap();

    let error = broker.gc_abandon_pending(&digest).unwrap_err();
    assert!(matches!(
        error,
        BrokerOpError::GcJournalAbandonRefused { .. }
    ));
    assert_eq!(std::fs::read(&journal_path).unwrap(), original);
    assert_eq!(
        std::fs::read(&archive_path).unwrap(),
        b"different journal bytes"
    );
    assert!(root.join("retained.txt").is_file());
}

#[test]
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn gc_abandon_revokes_schema_two_without_removing_retained_data() {
    let (_fixture, mut broker, root, _initial_digest) = registered_orphan_fixture();
    let journal_path = broker.main_root().join(".aethyme/gc-journal.json");
    let mut old_plan = broker.gc_plan().unwrap();
    old_plan.schema_version = 2;
    old_plan.age_anchor_ms = None;
    old_plan.finish_digest().unwrap();
    let old_digest = old_plan.digest.clone();
    let mut old_journal = GcJournal::from(old_plan);
    old_journal.schema_version = 2;
    write_journal(&journal_path, &old_journal).unwrap();
    let exact_legacy_bytes = std::fs::read(&journal_path).unwrap();

    let resume_error = broker.gc_apply(&old_digest).unwrap_err();
    assert!(matches!(
        &resume_error,
        BrokerOpError::InvalidGcJournal { reason }
            if reason.contains("schema 2 is no longer resumable")
                && reason.contains("gc abandon --confirm")
    ));
    assert_eq!(std::fs::read(&journal_path).unwrap(), exact_legacy_bytes);
    assert!(root.join("retained.txt").is_file());

    let report = broker.gc_abandon_pending(&old_digest).unwrap();
    assert_eq!(report.digest, old_digest);
    assert!(!journal_path.exists());
    assert_eq!(
        std::fs::read(broker.main_root().join(&report.archive_path)).unwrap(),
        exact_legacy_bytes
    );
    assert!(root.join("retained.txt").is_file());
    let fresh_plan = broker.gc_plan().unwrap();
    assert_eq!(fresh_plan.schema_version, 4);
    assert_ne!(fresh_plan.digest, old_digest);
}

#[test]
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn gc_forget_abandoned_allows_same_digest_new_cursor_then_abandon() {
    let (_fixture, mut broker, root, digest) = registered_orphan_fixture();
    let journal_path = broker.main_root().join(".aethyme/gc-journal.json");
    let first_bytes = std::fs::read(&journal_path).unwrap();
    let first = broker.gc_abandon_pending(&digest).unwrap();
    let archive_path = broker.main_root().join(&first.archive_path);
    assert_eq!(std::fs::read(&archive_path).unwrap(), first_bytes);

    // A plan digest identifies the reviewed plan, not the journal cursor.
    // Model a later journal with that same plan digest and newer progress.
    let mut next_journal: GcJournal = serde_json::from_slice(&first_bytes).unwrap();
    next_journal.rows_removed = next_journal.rows_removed.saturating_add(1);
    write_journal(&journal_path, &next_journal).unwrap();
    let next_bytes = std::fs::read(&journal_path).unwrap();
    assert_ne!(next_bytes, first_bytes);

    let collision = broker.gc_abandon_pending(&digest).unwrap_err();
    assert!(matches!(
        collision,
        BrokerOpError::GcJournalAbandonRefused { .. }
    ));
    assert_eq!(std::fs::read(&journal_path).unwrap(), next_bytes);
    assert_eq!(std::fs::read(&archive_path).unwrap(), first_bytes);

    broker.gc_forget_abandoned(&digest).unwrap();
    assert!(!archive_path.exists());
    assert_eq!(std::fs::read(&journal_path).unwrap(), next_bytes);

    let second = broker.gc_abandon_pending(&digest).unwrap();
    assert!(!journal_path.exists());
    assert_eq!(
        std::fs::read(broker.main_root().join(second.archive_path)).unwrap(),
        next_bytes
    );
    assert!(root.join("retained.txt").is_file());
}

#[test]
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn gc_abandon_reuses_exact_crash_window_archive_and_forget_only_removes_journal() {
    use std::os::unix::fs::PermissionsExt;

    let (_fixture, mut broker, root, digest) = registered_orphan_fixture();
    let journal_path = broker.main_root().join(".aethyme/gc-journal.json");
    let exact_pending_bytes = std::fs::read(&journal_path).unwrap();
    let state_directory = broker.main_root().join(".aethyme");
    let state_identity = gc_state_directory_identity(&state_directory).unwrap();
    let (archive_directory, archive_identity) =
        ensure_gc_journal_archive_directory(&state_directory, state_identity).unwrap();
    let archive_path = archive_directory.join(format!(
        "{GC_JOURNAL_ARCHIVE_PREFIX}{digest}{GC_JOURNAL_ARCHIVE_SUFFIX}"
    ));
    archive_gc_journal_bytes(
        &archive_directory,
        archive_identity,
        &archive_path,
        &exact_pending_bytes,
    )
    .unwrap();

    let forget_error = broker.gc_forget_abandoned(&digest).unwrap_err();
    assert!(matches!(
        forget_error,
        BrokerOpError::GcJournalAbandonRefused { .. }
    ));
    assert!(
        journal_path.exists(),
        "the active crash-window journal remains"
    );
    assert_eq!(std::fs::read(&archive_path).unwrap(), exact_pending_bytes);

    // Model termination after the synced temporary file was hard-linked
    // into its deterministic archive name but before the temporary name
    // was dropped. The public retry must verify and retire only this exact
    // same-inode temporary link before it clears the active journal.
    std::fs::remove_file(&archive_path).unwrap();
    sync_gc_state_directory(&archive_directory, archive_identity).unwrap();
    let archive_name = archive_path.file_name().unwrap().to_str().unwrap();
    let temporary_path = archive_directory.join(format!(".{archive_name}-crash-window"));
    let mut temporary = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary_path)
        .unwrap();
    use std::io::Write;
    temporary.write_all(&exact_pending_bytes).unwrap();
    temporary.sync_all().unwrap();
    drop(temporary);
    std::fs::set_permissions(&temporary_path, std::fs::Permissions::from_mode(0o600)).unwrap();
    std::fs::hard_link(&temporary_path, &archive_path).unwrap();
    sync_gc_state_directory(&archive_directory, archive_identity).unwrap();

    let report = broker.gc_abandon_pending(&digest).unwrap();
    assert_eq!(report.digest, digest);
    assert!(!journal_path.exists());
    assert_eq!(std::fs::read(&archive_path).unwrap(), exact_pending_bytes);
    assert!(!temporary_path.exists());
    assert!(root.join("retained.txt").is_file());

    let forgotten = broker.gc_forget_abandoned(&digest).unwrap();
    assert_eq!(forgotten.digest, digest);
    assert_eq!(forgotten.bytes_forgotten, exact_pending_bytes.len() as u64);
    assert!(!archive_path.exists());
    assert!(root.join("retained.txt").is_file());
}

#[test]
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn gc_forget_abandoned_retires_private_partial_and_synced_temporary_files() {
    use std::os::unix::fs::PermissionsExt;

    let (_fixture, mut broker, root, digest) = registered_orphan_fixture();
    let journal_path = broker.main_root().join(".aethyme/gc-journal.json");
    let exact_active_bytes = std::fs::read(&journal_path).unwrap();
    let state_directory = broker.main_root().join(".aethyme");
    let state_identity = gc_state_directory_identity(&state_directory).unwrap();
    let (archive_directory, archive_identity) =
        ensure_gc_journal_archive_directory(&state_directory, state_identity).unwrap();
    let archive_name = format!("{GC_JOURNAL_ARCHIVE_PREFIX}{digest}{GC_JOURNAL_ARCHIVE_SUFFIX}");
    let temporary_paths = [
        archive_directory.join(format!(".{archive_name}-partial1")),
        archive_directory.join(format!(".{archive_name}-synced1")),
    ];
    let partial_bytes = b"{\"schema_version\":";
    for (path, bytes) in temporary_paths
        .iter()
        .zip([partial_bytes.as_slice(), exact_active_bytes.as_slice()])
    {
        std::fs::write(path, bytes).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    sync_gc_state_directory(&archive_directory, archive_identity).unwrap();

    let blocked = broker.gc_abandon_pending(&digest).unwrap_err();
    assert!(matches!(
        blocked,
        BrokerOpError::GcJournalAbandonRefused { .. }
    ));
    assert_eq!(std::fs::read(&journal_path).unwrap(), exact_active_bytes);

    let report = broker.gc_forget_abandoned(&digest).unwrap();
    assert_eq!(report.digest, digest);
    assert_eq!(
        report.bytes_forgotten,
        (partial_bytes.len() + exact_active_bytes.len()) as u64
    );
    assert!(temporary_paths.iter().all(|path| !path.exists()));
    assert_eq!(std::fs::read(&journal_path).unwrap(), exact_active_bytes);
    let abandoned = broker.gc_abandon_pending(&digest).unwrap();
    assert!(!journal_path.exists());
    assert_eq!(
        std::fs::read(broker.main_root().join(abandoned.archive_path)).unwrap(),
        exact_active_bytes
    );
    assert!(root.join("retained.txt").is_file());
}

#[test]
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn gc_forget_refuses_suspicious_staging_without_unlinking_archive() {
    use std::os::unix::fs::PermissionsExt;

    let (_fixture, mut broker, root, digest) = registered_orphan_fixture();
    let report = broker.gc_abandon_pending(&digest).unwrap();
    let archive_path = broker.main_root().join(&report.archive_path);
    let archive_bytes = std::fs::read(&archive_path).unwrap();
    let archive_name = archive_path.file_name().unwrap().to_str().unwrap();
    let temporary_path = archive_path
        .parent()
        .unwrap()
        .join(format!(".{archive_name}-not_a_temp"));
    std::fs::write(&temporary_path, b"suspicious staging bytes").unwrap();
    std::fs::set_permissions(&temporary_path, std::fs::Permissions::from_mode(0o600)).unwrap();

    let error = broker.gc_forget_abandoned(&digest).unwrap_err();
    assert!(matches!(
        error,
        BrokerOpError::GcJournalAbandonRefused { .. }
    ));
    assert_eq!(std::fs::read(&archive_path).unwrap(), archive_bytes);
    assert_eq!(
        std::fs::read(&temporary_path).unwrap(),
        b"suspicious staging bytes"
    );
    assert!(root.join("retained.txt").is_file());
}

#[test]
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn gc_abandon_refuses_unknown_future_journal_schema() {
    let (_fixture, mut broker, root, digest) = registered_orphan_fixture();
    let journal_path = broker.main_root().join(".aethyme/gc-journal.json");
    let mut value: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&journal_path).unwrap()).unwrap();
    value["schema_version"] = serde_json::json!(5);
    let mut unknown_bytes = serde_json::to_vec_pretty(&value).unwrap();
    unknown_bytes.push(b'\n');
    std::fs::write(&journal_path, &unknown_bytes).unwrap();

    let error = broker.gc_abandon_pending(&digest).unwrap_err();
    assert!(matches!(error, BrokerOpError::InvalidGcJournal { .. }));
    assert_eq!(std::fs::read(&journal_path).unwrap(), unknown_bytes);
    assert!(
        !broker
            .main_root()
            .join(".aethyme/gc-journal-archives")
            .exists()
    );
    assert!(root.join("retained.txt").is_file());
}
