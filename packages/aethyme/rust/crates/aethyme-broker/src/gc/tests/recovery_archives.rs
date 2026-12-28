//! How long a recovery archive and what it needs are kept.

use super::*;
use crate::cleanup_resolve::OwnedRecoveryArchive;
use crate::retention::MIN_RECOVERY_ARCHIVE_RETENTION_MS;

#[test]
fn immutable_and_legacy_age_use_exact_boundary_and_fail_closed_on_clock_overflow() {
    let mut archive = OwnedRecoveryArchive {
        path: "/fixture/archive".into(),
        session_id: 1,
        head: "a".repeat(40),
        recovery_roots: vec![crate::cleanup_resolve::RecoveryRootProof {
            ref_name: "HEAD".into(),
            object_id: "a".repeat(40),
            available_from_delivery: false,
        }],
        created_at_ms: 100,
        minimum_archive_retention_ms: Some(MIN_RECOVERY_ARCHIVE_RETENTION_MS),
        prerequisite_refs: Vec::new(),
        retirement_digest: None,
        prerequisite_targets: Vec::new(),
        holds_uncommitted: false,
    };
    let minimum_age_ms = i64::try_from(MIN_RECOVERY_ARCHIVE_RETENTION_MS).unwrap();
    assert!(!recovery_archive_minimum_age_elapsed(&archive, 99));
    assert!(!recovery_archive_minimum_age_elapsed(
        &archive,
        100 + minimum_age_ms - 1
    ));
    assert!(recovery_archive_minimum_age_elapsed(
        &archive,
        100 + minimum_age_ms
    ));
    archive.created_at_ms = i64::MIN;
    assert!(!recovery_archive_minimum_age_elapsed(&archive, i64::MAX));
    archive.created_at_ms = 0;
    archive.minimum_archive_retention_ms = Some(u64::MAX);
    assert!(!recovery_archive_minimum_age_elapsed(&archive, i64::MAX));
    archive.created_at_ms = 100;
    archive.minimum_archive_retention_ms = None;
    assert!(!recovery_archive_minimum_age_elapsed(&archive, 99));
    assert!(!recovery_archive_minimum_age_elapsed(
        &archive,
        100 + minimum_age_ms - 1
    ));
    assert!(recovery_archive_minimum_age_elapsed(
        &archive,
        100 + minimum_age_ms
    ));
    archive.created_at_ms = i64::MIN;
    assert!(!recovery_archive_minimum_age_elapsed(&archive, i64::MAX));
}

#[test]
fn interrupted_v6_archive_removal_keeps_its_prerequisite_refs() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().canonicalize().unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join("README.md"), "fixture\n").unwrap();
    std::fs::write(root.join(".gitignore"), "/.aethyme/\n").unwrap();
    git(&root, &["add", "README.md", ".gitignore"]);
    git(&root, &["commit", "-qm", "fixture"]);
    std::fs::create_dir_all(root.join(".aethyme")).unwrap();
    std::fs::write(
        root.join(".aethyme/broker.toml"),
        "[retention]\nrecovery_archive_days = 1\n",
    )
    .unwrap();

    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(&root).unwrap();
    let session = broker
        .start_worktree("archive prerequisite fixture", None)
        .unwrap();
    let worktree = PathBuf::from(&session.worktree_path);
    std::fs::write(worktree.join("unique.txt"), "archive prerequisite\n").unwrap();
    git(&worktree, &["add", "unique.txt"]);
    git(&worktree, &["commit", "-qm", "unique archive work"]);
    broker.close(session.id).unwrap();
    let resolve_plan = broker
        .cleanup_resolve_retirement_plan(session.id, false)
        .unwrap();
    let archived = broker
        .cleanup_resolve_retirement_apply(session.id, &resolve_plan.digest, false)
        .unwrap();
    assert!(archived.worktree_removed);
    let archive = archived.archive;
    let initial_archive = broker.owned_recovery_archive(&archive).unwrap();
    assert!(!initial_archive.prerequisite_refs.is_empty());
    let pin_refs = initial_archive.prerequisite_refs.clone();

    let manifest_path = archive.join(crate::cleanup_resolve::MANIFEST_FILE);
    let mut manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&manifest_path).unwrap()).unwrap();
    assert_eq!(manifest["schema_version"], 6, "{manifest}");
    let created_at_ms = manifest["created_at_ms"].as_i64().unwrap();
    let aged_at_ms = created_at_ms - 16 * MILLIS_PER_DAY;
    let retirement_path = archive.join("retirement.json");
    let mut retirement: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&retirement_path).unwrap()).unwrap();
    assert_eq!(retirement["archive_created_at_ms"], created_at_ms);
    retirement["archive_created_at_ms"] = serde_json::json!(aged_at_ms);
    let retirement_bytes = serde_json::to_vec(&retirement).unwrap();
    manifest["retirement_record_sha256"] =
        serde_json::json!(format!("{:x}", Sha256::digest(&retirement_bytes)));
    manifest["created_at_ms"] = serde_json::json!(aged_at_ms);
    std::fs::write(&retirement_path, retirement_bytes).unwrap();
    std::fs::write(
        &manifest_path,
        serde_json::to_vec_pretty(&manifest).unwrap(),
    )
    .unwrap();

    let reviewed = broker.gc_plan().unwrap();
    assert_eq!(reviewed.recovery_archives.len(), 1, "{reviewed:?}");
    for prerequisite in &pin_refs {
        let output = Command::new("git")
            .args(["rev-parse", "--verify", &prerequisite.ref_name])
            .current_dir(&root)
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", prerequisite.ref_name);
        assert_eq!(
            String::from_utf8_lossy(&output.stdout).trim(),
            prerequisite.object_id
        );
    }

    let _interrupt_after_first_unlink =
        ArtifactSweepTestMutationInterrupt::after_first_unlink(&archive);
    let applied = broker.gc_apply(&reviewed.digest).unwrap();

    assert!(
        archive.exists(),
        "interrupted deletion leaves a partial archive"
    );
    assert!(
        applied.recovery_archives_removed.is_empty(),
        "partial deletion is not reported as complete: {applied:?}"
    );
    assert!(
        applied
            .failures
            .iter()
            .any(|failure| { failure.contains("test hook stopped after the first cache unlink") })
    );
    for prerequisite in &pin_refs {
        let output = Command::new("git")
            .args(["rev-parse", "--verify", &prerequisite.ref_name])
            .current_dir(&root)
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", prerequisite.ref_name);
        assert_eq!(
            String::from_utf8_lossy(&output.stdout).trim(),
            prerequisite.object_id
        );
    }
}
