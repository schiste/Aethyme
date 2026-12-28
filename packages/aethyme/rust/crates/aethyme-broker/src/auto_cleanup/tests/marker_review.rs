//! What an explicit marker review accepts, retains and refuses.

use super::*;

#[test]
fn marker_review_survives_a_renumbered_mount_that_reclaim_only_reproves() {
    let mut fixture = ArtifactUseReconcileFixture::new();
    let invocation_id = "reconcile-renumbered-mount-fixture";
    let mut child = fixture.start_running_marker(invocation_id);
    child.wait().unwrap();
    let marker_path = fixture.marker_path(invocation_id);
    fixture.age_witness_and_marker(&marker_path, 0, 0);

    let (cohort, registry) = fixture.close_and_bind();
    let plan = fixture.plan(&cohort, &registry);
    assert_eq!(plan.markers.len(), 1);
    assert!(
        matches!(
            &plan.markers[0].disposition,
            crate::file_lock::artifact_use::ArtifactUseReconcileDisposition::RemoveIfConfirmed
        ),
        "{:?}",
        plan.markers[0].disposition
    );

    let session_id = fixture.session.id;
    let checkout_root = fixture.checkout_root.clone();
    // Reclaim never accepts the renumbered witness as exact: this closed,
    // registered checkout on its branch is re-proven through Git, and the
    // cohort records the re-proof it needed.
    match fixture
        .broker
        .closed_artifact_checkout_cohort_for_session_detailed(session_id, &checkout_root, None)
        .unwrap()
    {
        ClosedArtifactCheckoutCohortResolution::Available(reclaim) => assert_eq!(
            reclaim.ownership_reproof(),
            Some(OWNERSHIP_REPROOF_DEVICE_RENUMBER)
        ),
        other => panic!("reclaim must re-prove the renumbered checkout: {other:?}"),
    }

    let report = fixture.apply(&cohort, &registry, &plan.digest).unwrap();
    assert!(matches!(
        &report.outcomes[0].outcome,
        crate::file_lock::artifact_use::ArtifactUseReconcileOutcomeKind::Removed { .. }
    ));
    assert!(!marker_path.exists());
}

#[test]
fn marker_review_retains_a_legacy_device_number_nothing_witnessed() {
    let mut fixture = ArtifactUseReconcileFixture::new();
    let invocation_id = "reconcile-unwitnessed-device-fixture";
    let mut child = fixture.start_running_marker(invocation_id);
    child.wait().unwrap();
    let marker_path = fixture.marker_path(invocation_id);
    fixture.age_witness_and_marker(&marker_path, u64::MAX, 0);

    let (cohort, registry) = fixture.close_and_bind();
    let plan = fixture.plan(&cohort, &registry);
    assert!(matches!(
        &plan.markers[0].disposition,
        crate::file_lock::artifact_use::ArtifactUseReconcileDisposition::Retain { reason }
            if reason.contains("no validated registry witness")
    ));
    assert!(marker_path.exists());
}

#[test]
fn marker_review_tolerates_unrelated_session_churn_without_writing_the_index() {
    let mut fixture = ArtifactUseReconcileFixture::new();
    let invocation_id = "reconcile-unrelated-churn-fixture";
    let mut child = fixture.start_running_marker(invocation_id);
    child.wait().unwrap();
    fixture.close_and_bind();

    let sibling = fixture
        .checkout_root
        .with_file_name("unrelated-sibling-checkout");
    std::fs::create_dir_all(&sibling).unwrap();
    fixture.start_other_session(&sibling);
    let before = fixture.index_snapshot();
    assert!(!before.2, "a new session must leave the index incomplete");
    assert_eq!(before.3, 1);

    let cohort = match fixture.review_cohort() {
        ClosedArtifactCheckoutCohortResolution::Available(cohort) => cohort,
        ClosedArtifactCheckoutCohortResolution::Unavailable(reason) => {
            panic!("unrelated churn refused marker review: {}", reason.code())
        }
    };
    assert_eq!(
        fixture.index_snapshot(),
        before,
        "review must not write the index"
    );
    assert_eq!(cohort.session_ids(), vec![fixture.session.id]);
}

#[test]
fn marker_review_refuses_pending_churn_that_touches_the_checkout() {
    for (label, nested) in [("same path", false), ("nested path", true)] {
        let mut fixture = ArtifactUseReconcileFixture::new();
        let invocation_id = "reconcile-touching-churn-fixture";
        let mut child = fixture.start_running_marker(invocation_id);
        child.wait().unwrap();
        fixture.close_and_bind();

        let touching = if nested {
            fixture.checkout_root.join("nested-checkout")
        } else {
            fixture.checkout_root.clone()
        };
        fixture.start_other_session(&touching);
        let before = fixture.index_snapshot();
        assert!(
            matches!(
                fixture.review_cohort(),
                ClosedArtifactCheckoutCohortResolution::Unavailable(
                    ClosedArtifactCheckoutCohortUnavailableReason::IndexIncomplete
                )
            ),
            "{label}"
        );
        assert_eq!(fixture.index_snapshot(), before, "{label}");
    }
}

#[test]
fn marker_review_retires_a_removed_predecessors_markers_after_a_renumbered_mount() {
    let mut fixture = ArtifactUseReconcileFixture::new();
    let predecessor_id = fixture.session.id;
    let leftover = fixture.retire_into_successor_at_same_path("reconcile-predecessor");
    let successor_marker = "reconcile-successor";
    let mut child = fixture.start_running_marker(successor_marker);
    child.wait().unwrap();
    let successor_path = fixture.marker_path(successor_marker);

    // Both spawns were witnessed before a remount renumbered every device.
    // The predecessor's checkout object had its own inode; its leftover
    // marker names exactly that object.
    let live_inode = fixture
        .broker
        .store()
        .spawned_worktree_instance_witness(fixture.session.id)
        .unwrap()
        .unwrap()
        .worktree_inode;
    let retired_inode = live_inode ^ (1 << 40);
    fixture.age_saved_witness(predecessor_id, Some(retired_inode));
    fixture.age_saved_witness(fixture.session.id, None);
    fixture.age_marker_naming(&leftover, predecessor_id, Some(retired_inode));
    fixture.age_marker_naming(&successor_path, fixture.session.id, None);

    let (cohort, registry) = fixture.close_and_bind();
    assert_eq!(cohort.session_ids(), vec![fixture.session.id]);
    assert!(cohort.retired_predecessor_witness(predecessor_id).is_some());
    let plan = fixture.plan(&cohort, &registry);
    assert_eq!(plan.markers.len(), 2);
    for marker in &plan.markers {
        assert!(
            matches!(
                &marker.disposition,
                crate::file_lock::artifact_use::ArtifactUseReconcileDisposition::RemoveIfConfirmed
            ),
            "session {}: {:?}",
            marker.session_id,
            marker.disposition
        );
    }
    let report = fixture.apply(&cohort, &registry, &plan.digest).unwrap();
    assert!(report.stopped.is_none());
    assert!(!leftover.exists());
    assert!(!successor_path.exists());
}

/// A session `--replace-stale` retired never owned a checkout of its
/// own: its successor kept working in it. Its alias must not block the
/// cohort, and its killed producer's marker must be reconcilable, whether
/// the link was recorded or only left by an earlier binary's transaction.
#[test]
fn marker_review_settles_a_marker_left_by_a_session_replace_stale_retired() {
    for evidence in [
        HandoverEvidence::Recorded,
        HandoverEvidence::LegacyTimestamp,
    ] {
        let mut fixture = ArtifactUseReconcileFixture::new();
        let owner_id = fixture.session.id;
        let (replaced_id, marker) = fixture.hand_over_by_replace_stale(evidence);
        assert_eq!(
            fixture
                .broker
                .store()
                .session_replacement_successor(replaced_id)
                .unwrap(),
            Some(fixture.session.id),
            "{evidence:?}"
        );

        let (cohort, registry) = fixture.close_and_bind();
        let mut members = cohort.session_ids();
        members.sort_unstable();
        assert_eq!(members, vec![owner_id, fixture.session.id], "{evidence:?}");
        assert!(cohort.worked_in_live_checkout(replaced_id), "{evidence:?}");
        let plan = fixture.plan(&cohort, &registry);
        assert_eq!(plan.markers.len(), 1, "{evidence:?}");
        assert!(
            matches!(
                &plan.markers[0].disposition,
                crate::file_lock::artifact_use::ArtifactUseReconcileDisposition::RemoveIfConfirmed
            ),
            "{evidence:?}: {:?}",
            plan.markers[0].disposition
        );
        let report = fixture.apply(&cohort, &registry, &plan.digest).unwrap();
        assert!(report.stopped.is_none(), "{evidence:?}");
        assert!(!marker.exists(), "{evidence:?}");
    }
}

/// Without replacement evidence, a cleaned session recorded at the same
/// path is an outside occupant the cohort cannot account for.
#[test]
fn marker_review_still_refuses_a_same_path_cleaned_alias_without_a_handover() {
    let mut fixture = ArtifactUseReconcileFixture::new();
    let (replaced_id, marker) = fixture.hand_over_by_replace_stale(HandoverEvidence::None);
    assert_eq!(
        fixture
            .broker
            .store()
            .session_replacement_successor(replaced_id)
            .unwrap(),
        None
    );
    assert!(matches!(
        fixture.close_and_review(),
        ClosedArtifactCheckoutCohortResolution::Unavailable(
            ClosedArtifactCheckoutCohortUnavailableReason::AliasOverlapOutsideCohort
        )
    ));
    assert!(marker.exists());
}

#[test]
fn marker_review_retains_a_predecessor_marker_naming_another_checkout_object() {
    let mut fixture = ArtifactUseReconcileFixture::new();
    let predecessor_id = fixture.session.id;
    let leftover = fixture.retire_into_successor_at_same_path("reconcile-predecessor-mismatch");
    let live_inode = fixture
        .broker
        .store()
        .spawned_worktree_instance_witness(fixture.session.id)
        .unwrap()
        .unwrap()
        .worktree_inode;
    let retired_inode = live_inode ^ (1 << 40);
    fixture.age_saved_witness(predecessor_id, Some(retired_inode));
    fixture.age_saved_witness(fixture.session.id, None);
    // The marker names an object the predecessor's witness never saw.
    fixture.age_marker_naming(&leftover, predecessor_id, Some(retired_inode ^ 1));

    let (cohort, registry) = fixture.close_and_bind();
    assert!(cohort.retired_predecessor_witness(predecessor_id).is_some());
    let plan = fixture.plan(&cohort, &registry);
    assert_eq!(plan.markers.len(), 1);
    assert!(matches!(
        &plan.markers[0].disposition,
        crate::file_lock::artifact_use::ArtifactUseReconcileDisposition::Retain { reason }
            if reason.contains("checkout root inode")
    ));
    let report = fixture.apply(&cohort, &registry, &plan.digest).unwrap();
    assert!(report.stopped.is_none());
    assert!(leftover.exists());
}

#[test]
fn marker_review_retains_a_checkout_device_number_nothing_witnessed() {
    let mut fixture = ArtifactUseReconcileFixture::new();
    let invocation_id = "reconcile-unwitnessed-checkout-device-fixture";
    let mut child = fixture.start_running_marker(invocation_id);
    child.wait().unwrap();
    let marker_path = fixture.marker_path(invocation_id);
    fixture.age_witness_and_marker(&marker_path, 0, u64::MAX);

    let (cohort, registry) = fixture.close_and_bind();
    let plan = fixture.plan(&cohort, &registry);
    assert!(
        matches!(
            &plan.markers[0].disposition,
            crate::file_lock::artifact_use::ArtifactUseReconcileDisposition::Retain { reason }
                if reason == "artifact-use marker checkout root device does not match"
        ),
        "{:?}",
        plan.markers[0].disposition
    );
    assert!(marker_path.exists());
}

#[test]
fn marker_review_still_refuses_a_live_process_after_a_renumbered_mount() {
    let mut fixture = ArtifactUseReconcileFixture::new();
    let invocation_id = "reconcile-renumbered-live-fixture";
    let mut child = fixture.start_running_marker(invocation_id);
    let marker_path = fixture.marker_path(invocation_id);
    fixture.age_witness_and_marker(&marker_path, 0, 0);

    let (cohort, registry) = fixture.close_and_bind();
    let plan = fixture.plan(&cohort, &registry);
    let disposition = plan.markers[0].disposition.clone();
    child.wait().unwrap();
    assert!(
        !matches!(
            disposition,
            crate::file_lock::artifact_use::ArtifactUseReconcileDisposition::RemoveIfConfirmed
        ),
        "{disposition:?}"
    );
}
