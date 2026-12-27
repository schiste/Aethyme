//! What a reconciliation may do with one marker.

use super::*;

pub(super) fn reconciliation_disposition(
    locations: &ArtifactUseLocations,
    selected_session_id: i64,
    cohort: &crate::auto_cleanup::ClosedArtifactCheckoutCohort,
    registry: &crate::worktree_registry::ArtifactUsePrimaryRootWitnessGuard,
    record: &ReconcileMarkerRecord,
) -> ArtifactUseReconcileDisposition {
    let marker = &record.marker;
    let retain = |reason: &str| ArtifactUseReconcileDisposition::Retain {
        reason: reason.to_owned(),
    };
    let unknown = |reason: &str| ArtifactUseReconcileDisposition::Unknown {
        reason: reason.to_owned(),
    };
    let session_ids = cohort.session_ids();
    // A cleaned predecessor's marker named the checkout object that was
    // removed before this one existed, so it is matched against that
    // object's saved witness instead of the live checkout.
    let retired_witness = (!session_ids.contains(&marker.session_id))
        .then(|| cohort.retired_predecessor_witness(marker.session_id))
        .flatten()
        .filter(|witness| Path::new(&witness.worktree_path) == locations.checkout_root);
    let checkout_object =
        retired_witness.map_or(CheckoutObject::Live, |witness| CheckoutObject::Retired {
            device: witness.worktree_device,
            inode: witness.worktree_inode,
        });
    let checkout_device_witnessed = marker.schema_version == LEGACY_MARKER_SCHEMA_VERSION
        && cohort.witnesses_checkout_root_device(
            &locations.checkout_root,
            marker.checkout_device,
            marker.checkout_inode,
        );
    if let Some(reason) = marker_identity_mismatch_for(
        locations,
        marker,
        LegacyDevicePolicy::Review {
            checkout_device_witnessed,
        },
        checkout_object,
    ) {
        return retain(reason);
    }
    if record.filename != format!("{}.json", marker.nonce) {
        return retain("marker nonce does not match its filename");
    }
    // A predecessor that `--replace-stale` handed this checkout over from
    // worked in this same live object, so its marker is checked as live.
    if !session_ids.contains(&selected_session_id)
        || (!cohort.worked_in_live_checkout(marker.session_id) && retired_witness.is_none())
    {
        return retain("marker session is not in the exact closed checkout cohort");
    }
    // Schema 1 keeps the existing registry translation for its saved
    // primary device. Schema 2 is already bound to both current stable UUIDs
    // above, so require the validated witness for the current primary object.
    let (registry_device, registry_inode) = if marker.schema_version == LEGACY_MARKER_SCHEMA_VERSION
    {
        (marker.primary_device, marker.primary_inode)
    } else {
        (
            locations.primary_identity.device,
            locations.primary_identity.inode,
        )
    };
    // A legacy marker saved only a mount-scoped device number. Besides the
    // registry's history, the cohort's verified spawn witnesses may have seen
    // that number on this repository's `.git`.
    let legacy_device_witnessed = marker.schema_version == LEGACY_MARKER_SCHEMA_VERSION
        && cohort.witnesses_primary_git_device(&locations.primary_root, marker.primary_device);
    if !legacy_device_witnessed
        && !registry.matches_marker_identity(
            Path::new(&marker.primary_root),
            registry_device,
            registry_inode,
        )
    {
        return retain("primary device identity has no validated registry witness");
    }
    if marker.phase != ArtifactUsePhase::Running {
        return retain("pre-dispatch marker has no process absence proof");
    }
    let Some(process) = marker.process.as_ref() else {
        return unknown("running marker has no process identity");
    };
    if let Err(reason) = validate_reconciliation_process_identity(process) {
        return unknown(reason);
    }
    #[cfg(unix)]
    {
        match observe_process_identity(process) {
            ProcessIdentityObservation::Same => {
                return retain("recorded producer PID and start token are still present");
            }
            ProcessIdentityObservation::Unknown => {
                return unknown("producer PID/start identity could not be inspected");
            }
            ProcessIdentityObservation::Absent | ProcessIdentityObservation::Reused => {}
        }
        let process_group_absent = crate::gates::gate_process_group_absent(process.process_group);
        if !process_group_absent {
            return unknown("recorded process group is present or could not be proven absent");
        }
        let final_identity = observe_process_identity(process);
        if process_and_group_proof_allows_removal(final_identity, process_group_absent) {
            ArtifactUseReconcileDisposition::RemoveIfConfirmed
        } else {
            match final_identity {
                ProcessIdentityObservation::Same => {
                    retain("recorded producer PID/start token reappeared during proof")
                }
                ProcessIdentityObservation::Unknown => {
                    unknown("producer PID/start identity became unknown during proof")
                }
                ProcessIdentityObservation::Absent | ProcessIdentityObservation::Reused => {
                    unreachable!("absent/reused identities with an absent group are removable")
                }
            }
        }
    }
    #[cfg(not(unix))]
    {
        unknown("process absence proof is unavailable on this platform")
    }
}
