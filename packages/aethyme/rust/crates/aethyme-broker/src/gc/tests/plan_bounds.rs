//! What bounds a plan: deadlines, entry budgets and unreadable files.

use super::*;

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn environment_cache_inventory_uses_the_broker_host_state() {
    let repository = tempfile::tempdir().unwrap();
    let (storage, mut broker) = pacing_fixture_broker(repository.path());
    let root = storage.host_state_dir().join("environments");
    let cache = root.join("cache");
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::create_dir(cache.join("unexpected-directory")).unwrap();

    let plan = broker.gc_plan_recorded().unwrap();
    let inventory = plan.environment_cache.expect("fixture inventory");
    assert!(
        Path::new(&inventory.root).starts_with(&root),
        "{inventory:?}"
    );
    assert_eq!(inventory.refusal_code.as_deref(), Some("unsafe_path"));
    assert!(plan.environment_caches.is_empty());
}

#[cfg(unix)]
#[test]
fn bounded_file_open_refuses_a_fifo_without_waiting_for_a_writer() {
    use std::os::unix::ffi::OsStrExt;

    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("gate.log");
    let encoded = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
    // SAFETY: `encoded` is a NUL-terminated path into this live TempDir.
    assert_eq!(unsafe { libc::mkfifo(encoded.as_ptr(), 0o600) }, 0);

    let started = Instant::now();
    let result = open_regular_file_nonblocking(&path);

    assert!(result.is_err(), "a FIFO is not a regular gate log");
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "nonblocking open must not wait for a FIFO writer"
    );
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn an_expired_retention_deadline_marks_unknown_without_partial_candidates() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join("README.md"), "fixture\n").unwrap();
    git(&root, &["add", "README.md"]);
    git(&root, &["commit", "-qm", "fixture"]);
    std::fs::create_dir_all(root.join(".aethyme")).unwrap();

    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(&root).unwrap();
    let plan = broker
        .gc_plan_scanned_until(
            crate::SizeScan::Recorded,
            false,
            Some(Instant::now() - Duration::from_millis(1)),
        )
        .unwrap();

    for expected in ["closed_sessions", "gc_rows", "gate_cache_inventory"] {
        assert!(
            plan.deferred_checks.iter().any(|check| check == expected),
            "expired inventory must report {expected} as deferred: {:?}",
            plan.deferred_checks
        );
    }
    assert_eq!(plan.budget_verdict, crate::BudgetVerdict::Unknown);
    assert!(!plan.clears_retained_bytes_budget);
    assert!(plan.rows.is_empty());
    assert!(plan.files.is_empty());
    assert!(plan.gate_caches.is_empty());
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn expired_measured_gc_plan_has_no_apply_digest() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join("README.md"), "fixture\n").unwrap();
    git(&root, &["add", "README.md"]);
    git(&root, &["commit", "-qm", "fixture"]);
    std::fs::create_dir_all(root.join(".aethyme")).unwrap();

    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(&root).unwrap();
    let plan = broker
        .gc_plan_scanned_until(
            crate::SizeScan::Measure,
            false,
            Some(Instant::now() - Duration::from_millis(1)),
        )
        .unwrap();

    assert!(plan.digest.is_empty());
    assert!(
        plan.deferred_checks
            .iter()
            .any(|check| check == "plan_deadline")
    );
    assert!(plan.rows.is_empty());
    assert!(plan.files.is_empty());
    assert!(plan.worktrees.is_empty());
    assert!(plan.artifacts.is_empty());
    assert!(plan.orphans.is_empty());
    assert!(plan.gate_caches.is_empty());
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn bounded_artifact_discovery_stops_after_its_entry_budget() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    for index in 0..64 {
        std::fs::write(root.join(format!("fixture-{index}.txt")), "fixture\n").unwrap();
    }
    let checkout = GitRepo::discover(&root).unwrap();

    let (scan, complete) = collect_artifact_scan_until(
        &root,
        &[],
        &checkout,
        Instant::now() + Duration::from_secs(2),
        8,
    );

    assert!(!complete, "exceeding the entry budget is incomplete");
    assert!(scan.classified.is_empty());
    assert!(scan.declined.is_empty());
}

#[test]
fn the_test_discovery_entry_limit_only_lowers_the_cap_of_a_throwaway_repository() {
    let throwaway = tempfile::tempdir().unwrap();
    let entries = |value: &str| {
        artifact_sweep_discovery_entry_budget_from(
            Some(std::ffi::OsStr::new(value)),
            throwaway.path(),
        )
    };
    assert_eq!(entries("0"), 0);
    assert_eq!(entries(" 7 "), 7);
    assert_eq!(
        entries(&(ARTIFACT_SWEEP_DISCOVERY_ENTRY_BUDGET + 1).to_string()),
        ARTIFACT_SWEEP_DISCOVERY_ENTRY_BUDGET,
        "the test limit never raises the production cap"
    );
    assert_eq!(entries("many"), ARTIFACT_SWEEP_DISCOVERY_ENTRY_BUDGET);
    assert_eq!(
        artifact_sweep_discovery_entry_budget_from(None, throwaway.path()),
        ARTIFACT_SWEEP_DISCOVERY_ENTRY_BUDGET
    );

    let checkout = Path::new(env!("CARGO_MANIFEST_DIR"));
    assert!(
        !crate::host_state::path_is_ephemeral(checkout),
        "this test needs a checkout outside the temporary directory"
    );
    assert_eq!(
        artifact_sweep_discovery_entry_budget_from(Some(std::ffi::OsStr::new("0")), checkout),
        ARTIFACT_SWEEP_DISCOVERY_ENTRY_BUDGET,
        "a real checkout keeps the production cap"
    );
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn bounded_artifact_discovery_defers_when_git_ignore_check_fails() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    std::fs::create_dir_all(root.join("unclassified-output")).unwrap();
    let checkout = GitRepo::discover(&root).unwrap();
    std::fs::remove_dir_all(root.join(".git")).unwrap();

    let (scan, complete) = collect_artifact_scan_until(
        &root,
        &[],
        &checkout,
        Instant::now() + Duration::from_secs(2),
        64,
    );

    assert!(
        !complete,
        "a failed check-ignore is an incomplete inventory"
    );
    assert!(scan.classified.is_empty());
    assert!(scan.declined.is_empty());
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn oversized_size_cache_is_deferred_without_overwriting_it() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join("README.md"), "fixture\n").unwrap();
    git(&root, &["add", "README.md"]);
    git(&root, &["commit", "-qm", "fixture"]);
    let runtime = root.join(".aethyme");
    std::fs::create_dir_all(&runtime).unwrap();
    let cache_path = runtime.join("worktree-sizes.json");
    // The bounded size-cache reader admits at most 8 MiB.
    let original = vec![b'x'; 8 * 1024 * 1024 + 1];
    std::fs::write(&cache_path, &original).unwrap();

    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(&root).unwrap();
    let plan = broker
        .gc_plan_scanned_until(
            crate::SizeScan::Measure,
            false,
            Some(Instant::now() + Duration::from_secs(5)),
        )
        .unwrap();

    assert!(plan.digest.is_empty());
    assert!(
        plan.deferred_checks
            .iter()
            .any(|check| check == "cleanup_size_records")
    );
    assert_eq!(std::fs::read(cache_path).unwrap(), original);
}
