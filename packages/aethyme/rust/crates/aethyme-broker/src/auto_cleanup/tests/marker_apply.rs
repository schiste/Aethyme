//! Applying a reviewed marker plan.

use super::*;

#[cfg(all(unix, any(target_os = "linux", target_os = "macos")))]
#[test]
fn explicit_artifact_use_plan_then_apply_removes_only_proven_quiescent_marker() {
    let mut fixture = ArtifactUseReconcileFixture::new();
    let invocation_id = "reconcile-positive-fixture";
    let mut child = fixture.start_running_marker(invocation_id);
    child.wait().unwrap();
    let (cohort, registry) = fixture.close_and_bind();
    let marker_path = fixture.marker_path(invocation_id);

    let plan = fixture.plan(&cohort, &registry);
    assert_eq!(plan.markers.len(), 1);
    assert!(matches!(
        &plan.markers[0].disposition,
        crate::file_lock::artifact_use::ArtifactUseReconcileDisposition::RemoveIfConfirmed
    ));

    let report = fixture.apply(&cohort, &registry, &plan.digest).unwrap();
    assert_eq!(report.plan_digest, plan.digest);
    assert_eq!(report.outcomes.len(), 1);
    assert!(matches!(
        &report.outcomes[0].outcome,
        crate::file_lock::artifact_use::ArtifactUseReconcileOutcomeKind::Removed {
            directory_sync:
                crate::file_lock::artifact_use::ArtifactUseReconcileDirectorySync::Synced
        }
    ));
    assert!(report.stopped.is_none());
    assert!(!marker_path.exists());
}

#[cfg(target_os = "macos")]
#[test]
fn explicit_artifact_use_v2_reconcile_uses_current_registry_and_requires_quiescence() {
    use std::io::Write;

    let mut fixture = ArtifactUseReconcileFixture::new();
    let invocation_id = "reconcile-v2-remounted-primary-fixture";
    let mut child = fixture.start_waiting_running_marker(invocation_id);
    let marker_path = fixture.marker_path(invocation_id);
    let bytes = std::fs::read(&marker_path).unwrap();
    let mut marker: crate::file_lock::artifact_use::ArtifactUseMarker =
        serde_json::from_slice(&bytes).unwrap();
    assert_eq!(marker.schema_version, 2);
    assert!(marker.primary_volume_uuid.is_some());
    assert!(marker.checkout_volume_uuid.is_some());
    assert_ne!(marker.primary_device, u64::MAX);
    marker.primary_device = u64::MAX;
    let live_marker = marker.clone();
    std::fs::write(&marker_path, serde_json::to_vec(&marker).unwrap()).unwrap();

    let (cohort, registry) = fixture.close_and_bind();
    let live_plan = fixture.plan(&cohort, &registry);
    assert_eq!(live_plan.markers.len(), 1);
    assert!(matches!(
        &live_plan.markers[0].disposition,
        crate::file_lock::artifact_use::ArtifactUseReconcileDisposition::Retain { reason }
            if reason.contains("PID and start token are still present")
    ));
    let live_report = fixture
        .apply(&cohort, &registry, &live_plan.digest)
        .unwrap();
    assert!(matches!(
        &live_report.outcomes[0].outcome,
        crate::file_lock::artifact_use::ArtifactUseReconcileOutcomeKind::Retained { reason }
            if reason.contains("PID and start token are still present")
    ));
    assert!(marker_path.exists());

    let mut unknown_marker = live_marker.clone();
    unknown_marker.process.as_mut().unwrap().start_time = None;
    std::fs::write(&marker_path, serde_json::to_vec(&unknown_marker).unwrap()).unwrap();
    let unknown_plan = fixture.plan(&cohort, &registry);
    assert!(matches!(
        &unknown_plan.markers[0].disposition,
        crate::file_lock::artifact_use::ArtifactUseReconcileDisposition::Unknown { reason }
            if reason.contains("start token")
    ));
    let unknown_report = fixture
        .apply(&cohort, &registry, &unknown_plan.digest)
        .unwrap();
    assert!(matches!(
        &unknown_report.outcomes[0].outcome,
        crate::file_lock::artifact_use::ArtifactUseReconcileOutcomeKind::Unknown { reason }
            if reason.contains("start token")
    ));
    assert!(marker_path.exists());

    std::fs::write(&marker_path, serde_json::to_vec(&live_marker).unwrap()).unwrap();
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"release\n")
        .unwrap();
    child.wait().unwrap();

    let quiescent_plan = fixture.plan(&cohort, &registry);
    assert!(matches!(
        &quiescent_plan.markers[0].disposition,
        crate::file_lock::artifact_use::ArtifactUseReconcileDisposition::RemoveIfConfirmed
    ));
    let quiescent_report = fixture
        .apply(&cohort, &registry, &quiescent_plan.digest)
        .unwrap();
    assert!(matches!(
        &quiescent_report.outcomes[0].outcome,
        crate::file_lock::artifact_use::ArtifactUseReconcileOutcomeKind::Removed {
            directory_sync:
                crate::file_lock::artifact_use::ArtifactUseReconcileDirectorySync::Synced
        }
    ));
    assert!(!marker_path.exists());
}

#[cfg(all(unix, any(target_os = "linux", target_os = "macos")))]
#[test]
fn explicit_artifact_use_apply_refuses_atomic_marker_replacement() {
    let mut fixture = ArtifactUseReconcileFixture::new();
    let invocation_id = "reconcile-marker-replacement-fixture";
    let mut child = fixture.start_running_marker(invocation_id);
    child.wait().unwrap();
    let (cohort, registry) = fixture.close_and_bind();
    let marker_path = fixture.marker_path(invocation_id);
    let plan = fixture.plan(&cohort, &registry);

    let mut replacement = std::fs::read(&marker_path).unwrap();
    replacement.push(b'\n');
    let replacement_path = marker_path.with_extension("json-replacement");
    std::fs::write(&replacement_path, &replacement).unwrap();
    std::fs::rename(&replacement_path, &marker_path).unwrap();

    assert!(fixture.apply(&cohort, &registry, &plan.digest).is_err());
    assert_eq!(std::fs::read(&marker_path).unwrap(), replacement);
}

#[cfg(all(unix, any(target_os = "linux", target_os = "macos")))]
#[test]
fn explicit_artifact_use_apply_refuses_changed_session_alias_set() {
    let mut fixture = ArtifactUseReconcileFixture::new();
    let invocation_id = "reconcile-alias-fixture";
    let mut child = fixture.start_running_marker(invocation_id);
    child.wait().unwrap();
    let (cohort, registry) = fixture.close_and_bind();
    let marker_path = fixture.marker_path(invocation_id);
    let plan = fixture.plan(&cohort, &registry);

    let mut changed_aliases = cohort.clone();
    let mut alias = changed_aliases.sessions[0].clone();
    alias.id = fixture.session.id + 1;
    changed_aliases.sessions.push(alias);

    assert!(
        fixture
            .apply(&changed_aliases, &registry, &plan.digest)
            .is_err()
    );
    assert!(marker_path.exists());
}

#[cfg(all(unix, any(target_os = "linux", target_os = "macos")))]
#[test]
fn explicit_artifact_use_apply_refuses_changed_closed_cohort_snapshot() {
    let mut fixture = ArtifactUseReconcileFixture::new();
    let invocation_id = "reconcile-cohort-fixture";
    let mut child = fixture.start_running_marker(invocation_id);
    child.wait().unwrap();
    let (cohort, registry) = fixture.close_and_bind();
    let marker_path = fixture.marker_path(invocation_id);
    let plan = fixture.plan(&cohort, &registry);

    let mut changed_cohort = cohort.clone();
    changed_cohort.sessions[0]
        .branch
        .push_str("-changed-after-review");

    assert!(
        fixture
            .apply(&changed_cohort, &registry, &plan.digest)
            .is_err()
    );
    assert!(marker_path.exists());
}

#[cfg(all(unix, any(target_os = "linux", target_os = "macos")))]
#[test]
fn explicit_artifact_use_apply_retains_marker_with_unavailable_start_token() {
    let mut fixture = ArtifactUseReconcileFixture::new();
    let invocation_id = "reconcile-unknown-process-fixture";
    let mut child = fixture.start_running_marker(invocation_id);
    let (cohort, registry) = fixture.close_and_bind();
    let marker_path = fixture.marker_path(invocation_id);
    let bytes = std::fs::read(&marker_path).unwrap();
    let mut marker: crate::file_lock::artifact_use::ArtifactUseMarker =
        serde_json::from_slice(&bytes).unwrap();
    marker.process.as_mut().unwrap().start_time = None;
    std::fs::write(&marker_path, serde_json::to_vec(&marker).unwrap()).unwrap();

    let plan = fixture.plan(&cohort, &registry);
    assert!(matches!(
        &plan.markers[0].disposition,
        crate::file_lock::artifact_use::ArtifactUseReconcileDisposition::Unknown { reason }
            if reason.contains("start token")
    ));
    let report = fixture.apply(&cohort, &registry, &plan.digest).unwrap();
    assert_eq!(report.outcomes.len(), 1);
    assert!(matches!(
        &report.outcomes[0].outcome,
        crate::file_lock::artifact_use::ArtifactUseReconcileOutcomeKind::Unknown { reason }
            if reason.contains("start token")
    ));
    assert!(report.stopped.is_none());
    assert!(marker_path.exists());
    child.wait().unwrap();
}

#[cfg(all(unix, any(target_os = "linux", target_os = "macos")))]
#[test]
fn explicit_artifact_use_apply_returns_prior_progress_when_later_marker_changes() {
    let mut fixture = ArtifactUseReconcileFixture::new();
    let mut first_child = fixture.start_running_marker("reconcile-mid-sequence-first");
    first_child.wait().unwrap();
    let mut later_child = fixture.start_running_marker("reconcile-mid-sequence-later");
    later_child.wait().unwrap();
    let (cohort, registry) = fixture.close_and_bind();
    let plan = fixture.plan(&cohort, &registry);
    assert_eq!(plan.markers.len(), 2);
    assert!(plan.markers.iter().all(|marker| matches!(
        &marker.disposition,
        crate::file_lock::artifact_use::ArtifactUseReconcileDisposition::RemoveIfConfirmed
    )));

    let first_filename = plan.markers[0].filename.clone();
    let later_filename = plan.markers[1].filename.clone();
    let first_path = fixture.marker_path(&plan.markers[0].invocation_id);
    let later_path = fixture.marker_path(&plan.markers[1].invocation_id);
    let mut changed_later_marker = false;
    let report = fixture
        .apply_with_after_unlink(&cohort, &registry, &plan.digest, |_, removed_filename| {
            if removed_filename == first_filename {
                let mut replacement = std::fs::read(&later_path).unwrap();
                replacement.push(b'\n');
                let replacement_path = later_path.with_extension("json-replacement");
                std::fs::write(&replacement_path, replacement).unwrap();
                std::fs::rename(replacement_path, &later_path).unwrap();
                changed_later_marker = true;
            }
        })
        .unwrap();

    assert!(changed_later_marker);
    assert_eq!(report.outcomes.len(), 2);
    assert_eq!(report.outcomes[0].filename, first_filename);
    assert!(matches!(
        &report.outcomes[0].outcome,
        crate::file_lock::artifact_use::ArtifactUseReconcileOutcomeKind::Removed {
            directory_sync:
                crate::file_lock::artifact_use::ArtifactUseReconcileDirectorySync::Synced
        }
    ));
    assert_eq!(report.outcomes[1].filename, later_filename);
    assert!(matches!(
        &report.outcomes[1].outcome,
        crate::file_lock::artifact_use::ArtifactUseReconcileOutcomeKind::Unknown { .. }
    ));
    let stop = report.stopped.unwrap();
    assert!(matches!(
        stop.kind,
        crate::file_lock::artifact_use::ArtifactUseReconcileApplyStopKind::InventoryChanged
    ));
    assert_eq!(stop.marker_filename, later_filename);
    assert!(!first_path.exists());
    assert!(later_path.exists());
}

#[cfg(all(unix, any(target_os = "linux", target_os = "macos")))]
#[test]
fn explicit_artifact_use_apply_reports_unconfirmed_unlink_when_directory_sync_fails() {
    let mut fixture = ArtifactUseReconcileFixture::new();
    let invocation_id = "reconcile-directory-sync-fixture";
    let mut child = fixture.start_running_marker(invocation_id);
    child.wait().unwrap();
    let (cohort, registry) = fixture.close_and_bind();
    let plan = fixture.plan(&cohort, &registry);
    assert_eq!(plan.markers.len(), 1);
    let marker_path = fixture.marker_path(invocation_id);
    let moved_directory = marker_path
        .parent()
        .unwrap()
        .with_extension("markers-moved");

    let report = fixture
        .apply_with_after_unlink(&cohort, &registry, &plan.digest, |marker_dir, filename| {
            if filename == plan.markers[0].filename {
                std::fs::rename(marker_dir, &moved_directory).unwrap();
            }
        })
        .unwrap();

    assert_eq!(report.outcomes.len(), 1);
    assert!(matches!(
        &report.outcomes[0].outcome,
        crate::file_lock::artifact_use::ArtifactUseReconcileOutcomeKind::Removed {
            directory_sync:
                crate::file_lock::artifact_use::ArtifactUseReconcileDirectorySync::Unconfirmed
        }
    ));
    let stop = report.stopped.unwrap();
    assert!(matches!(
        stop.kind,
        crate::file_lock::artifact_use::ArtifactUseReconcileApplyStopKind::MarkerDirectorySyncFailed
    ));
    assert!(!marker_path.exists());
    assert!(moved_directory.is_dir());
}

#[cfg(all(unix, any(target_os = "linux", target_os = "macos")))]
#[test]
fn explicit_artifact_use_apply_reports_known_retained_marker() {
    let mut fixture = ArtifactUseReconcileFixture::new();
    let invocation_id = "reconcile-predispatch-fixture";
    fixture.start_predispatch_marker(invocation_id);
    let (cohort, registry) = fixture.close_and_bind();
    let marker_path = fixture.marker_path(invocation_id);
    let plan = fixture.plan(&cohort, &registry);

    let report = fixture.apply(&cohort, &registry, &plan.digest).unwrap();

    assert_eq!(report.outcomes.len(), 1);
    assert!(matches!(
        &report.outcomes[0].outcome,
        crate::file_lock::artifact_use::ArtifactUseReconcileOutcomeKind::Retained { reason }
            if reason.contains("pre-dispatch")
    ));
    assert!(report.stopped.is_none());
    assert!(marker_path.exists());
}
