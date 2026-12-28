//! Unattended reconciliation of leaked artifact-use markers.

use super::*;

/// Counters, leftover markers and whether the checkout is still there
/// after unattended capacity removal passes over a merged closed checkout
/// whose marker `plant` leaves behind.
fn unattended_marker_case(
    plant: impl FnOnce(&Path, &Path, i64) -> Box<dyn FnOnce()>,
) -> (std::collections::BTreeMap<String, u64>, usize, bool) {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let (blocked_session, blocked) = closed_landed_checkout(&mut broker, "marked");
    let (_filler, filler) = closed_landed_checkout(&mut broker, "filler");
    record_merged_pull_request(&mut broker, blocked_session.id, 78);
    let root = broker.main_root().to_path_buf();
    let cleanup = plant(&root, &blocked, blocked_session.id);
    std::fs::write(
        root.join(".aethyme/config.toml"),
        "[worktrees]\nmax_checkouts = 1\n",
    )
    .unwrap();
    let recorder = crate::phase_telemetry::Recorder::default();
    let installed = crate::phase_telemetry::install(recorder.clone());
    for _ in 0..4 {
        if !blocked.exists() && !filler.exists() {
            break;
        }
        let _ = broker.run_capacity_removal_slice(Instant::now()).unwrap();
    }
    drop(installed);
    cleanup();
    let mut markers = 0;
    if let Ok(entries) = std::fs::read_dir(root.join(".aethyme/run/artifact-use")) {
        for entry in entries.flatten() {
            if entry.file_name().to_string_lossy().ends_with(".markers") {
                markers += std::fs::read_dir(entry.path()).unwrap().count();
            }
        }
    }
    let counters = recorder
        .totals()
        .1
        .into_iter()
        .filter(|(name, _)| name.starts_with("artifact_use_auto_reconcile_"))
        .collect();
    (counters, markers, blocked.exists())
}

fn plant_process_marker(
    root: &Path,
    checkout: &Path,
    session_id: i64,
    command: &str,
    leader_exits: bool,
) -> (std::process::Child, i32) {
    use std::os::unix::process::CommandExt;
    let admission = crate::file_lock::artifact_use::begin_artifact_use(
        root,
        checkout,
        session_id,
        "auto-reconcile-case",
    )
    .unwrap();
    let crate::file_lock::artifact_use::ArtifactUseAdmission::Admitted(mut producer) = admission
    else {
        panic!("artifact-use protocol should be available for this test");
    };
    let mut child = Command::new("sh")
        .args(["-c", command])
        .stdin(std::process::Stdio::piped())
        .process_group(0)
        .spawn()
        .unwrap();
    let pgid = i32::try_from(child.id()).unwrap();
    producer.mark_process_started(&child, pgid).unwrap();
    drop(producer);
    if leader_exits {
        drop(child.stdin.take());
        child.wait().unwrap();
    }
    (child, pgid)
}

/// Unattended removal reconciles the leaked markers of a closed checkout
/// (the explicit proof, run automatically) and then removes the checkout.
#[test]
fn unattended_cleanup_reconciles_a_dead_producers_marker_and_removes_the_checkout() {
    let (counters, markers, blocked_exists) = unattended_marker_case(|root, checkout, id| {
        let (mut child, _) = plant_process_marker(root, checkout, id, "exit 0", false);
        child.wait().unwrap();
        Box::new(|| {})
    });
    assert_eq!(
        counters.get("artifact_use_auto_reconcile_removed"),
        Some(&1),
        "{counters:?}"
    );
    assert_eq!(markers, 0, "the proven marker is removed");
    assert!(
        !blocked_exists,
        "the strict removal then takes the checkout: {counters:?}"
    );
}

/// Markers the proof does not clear are never touched, and keep the
/// checkout.
#[test]
fn unattended_cleanup_leaves_live_unproven_and_pre_dispatch_markers() {
    // A live producer.
    let (counters, markers, blocked_exists) = unattended_marker_case(|root, checkout, id| {
        let (mut child, _) = plant_process_marker(root, checkout, id, "read x", false);
        Box::new(move || {
            drop(child.stdin.take());
            child.wait().unwrap();
        })
    });
    assert_eq!((markers, blocked_exists), (1, true), "{counters:?}");
    assert_eq!(counters.get("artifact_use_auto_reconcile_removed"), None);
    assert!(
        counters
            .get("artifact_use_auto_reconcile_kept_live")
            .is_some_and(|n| *n >= 1),
        "{counters:?}"
    );

    // A pre-dispatch marker.
    let (counters, markers, blocked_exists) = unattended_marker_case(|root, checkout, id| {
        let admission = crate::file_lock::artifact_use::begin_artifact_use(
            root,
            checkout,
            id,
            "auto-reconcile-pre",
        )
        .unwrap();
        drop(admission);
        Box::new(|| {})
    });
    assert_eq!((markers, blocked_exists), (1, true), "{counters:?}");
    assert_eq!(counters.get("artifact_use_auto_reconcile_removed"), None);

    // A running marker without a process identity.
    let (counters, markers, blocked_exists) = unattended_marker_case(|root, checkout, id| {
        let path = crate::file_lock::artifact_use::write_running_marker_for_test(
            root,
            checkout,
            "identity-less",
            None,
        )
        .unwrap();
        // The helper names session 1; rewrite it to the session under test.
        let mut marker: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        marker["session_id"] = id.into();
        std::fs::write(&path, serde_json::to_vec(&marker).unwrap()).unwrap();
        Box::new(|| {})
    });
    assert_eq!((markers, blocked_exists), (1, true), "{counters:?}");
    assert_eq!(counters.get("artifact_use_auto_reconcile_removed"), None);
    assert!(
        counters
            .get("artifact_use_auto_reconcile_kept_unproven")
            .is_some_and(|n| *n >= 1),
        "{counters:?}"
    );

    // A leader that exited while a descendant keeps its group alive.
    let (counters, markers, blocked_exists) = unattended_marker_case(|root, checkout, id| {
        let (_, pgid) = plant_process_marker(root, checkout, id, "sleep 30 & read x", true);
        Box::new(move || {
            // SAFETY: SIGKILL to the test's own process group.
            unsafe { libc::kill(-pgid, libc::SIGKILL) };
        })
    });
    assert_eq!((markers, blocked_exists), (1, true), "{counters:?}");
    assert_eq!(counters.get("artifact_use_auto_reconcile_removed"), None);
    assert!(
        counters
            .get("artifact_use_auto_reconcile_kept_unproven")
            .is_some_and(|n| *n >= 1),
        "{counters:?}"
    );
}
