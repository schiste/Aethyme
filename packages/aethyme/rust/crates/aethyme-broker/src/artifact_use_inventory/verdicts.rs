//! Classifying a marker and deciding what to do with it.

use super::*;

/// The class of `marker`'s checkout given what the key resolved to.
pub(super) fn marker_class_for(
    marker: &ArtifactUseMarker,
    resolved: &Resolved,
    presence: Option<&CheckoutPresence>,
) -> CheckoutClass {
    match (resolved, presence) {
        (Resolved::Path(path), Some(presence)) => marker_class(marker, path, presence),
        _ => CheckoutClass::Unknown,
    }
}

/// The class of the checkout object `marker` recorded, given what is at
/// `path` now. Only a differing inode, or differing stable volume UUIDs,
/// prove another object; a schema-1 marker's device numbers change on remount
/// and prove nothing.
fn marker_class(
    marker: &ArtifactUseMarker,
    path: &Path,
    presence: &CheckoutPresence,
) -> CheckoutClass {
    match presence {
        CheckoutPresence::Gone => CheckoutClass::Gone,
        CheckoutPresence::VolumeAbsent => CheckoutClass::VolumeAbsent,
        CheckoutPresence::Unknown => CheckoutClass::Unknown,
        CheckoutPresence::Exists(identity) => {
            if marker.checkout_inode != identity.inode {
                return CheckoutClass::Replaced;
            }
            if marker.schema_version == STABLE_MARKER_SCHEMA_VERSION
                && let (Some(recorded), Some(current)) = (
                    marker.checkout_volume_uuid,
                    capture_stable_volume_uuid(path, identity),
                )
                && recorded != current
            {
                return CheckoutClass::Replaced;
            }
            CheckoutClass::Live
        }
    }
}

/// The rules. Called with a fresh read of the marker, under both locks, and
/// the process proofs read before them (`None`: none, so none can remove).
pub(super) fn decide(
    marker: &ArtifactUseMarker,
    class: CheckoutClass,
    marker_path: &Path,
    checkout: Option<&Path>,
    world: &dyn InventoryWorld,
    limits: &InventoryLimits,
    evidence: Option<Evidence>,
) -> Decision {
    // What the producer's process proofs allow: only a process and group
    // proven gone remove; the same live process keeps; anything else (an
    // unknown observation, an invalid identity, an unreadable group) keeps.
    let by_proof = |removing: &'static str| match evidence {
        Some(Evidence {
            proven_gone: true, ..
        }) => Decision::Remove(removing),
        Some(Evidence {
            same_alive: true, ..
        }) => Decision::KeepProducerAlive("producer_present"),
        _ => Decision::KeepUnproven("producer_not_proved_exited"),
    };
    match class {
        CheckoutClass::VolumeAbsent => Decision::KeepUnproven("volume_absent"),
        CheckoutClass::Unknown => Decision::KeepUnproven("checkout_unexamined"),
        // The checkout object the marker protects no longer exists: no
        // producer holds the lock, so only a producer proven gone lets its
        // marker go (its process may yet exit and report).
        CheckoutClass::Gone | CheckoutClass::Replaced => {
            let reason = if class == CheckoutClass::Gone {
                "checkout_gone"
            } else {
                "checkout_replaced"
            };
            match (&marker.phase, marker.process.as_ref()) {
                (ArtifactUsePhase::Running, None) => {
                    Decision::KeepUnproven("running_without_identity")
                }
                (_, Some(_)) => by_proof(reason),
                (ArtifactUsePhase::PreDispatch, None) => Decision::Remove(reason),
            }
        }
        CheckoutClass::Live => match (&marker.phase, marker.process.as_ref()) {
            (ArtifactUsePhase::Running, Some(_)) => by_proof("producer_exited"),
            (ArtifactUsePhase::Running, None) => Decision::KeepUnproven("running_without_identity"),
            (ArtifactUsePhase::PreDispatch, Some(_)) => {
                Decision::KeepUnproven("pre_dispatch_with_process")
            }
            (ArtifactUsePhase::PreDispatch, None) => {
                // The lock proves no producer is alive; the marker proves
                // nothing (a child may have run: the broker killed between
                // spawn and persist, or a failed identity capture). The
                // quiet window makes a live orphan unlikely and the
                // process-use snapshot checks for one.
                let Some(checkout) = checkout else {
                    return Decision::KeepUnproven("checkout_unexamined");
                };
                if !file_older_than(marker_path, limits.quiet) {
                    return Decision::KeepUnproven("pre_dispatch_young");
                }
                if !world.owner_quiet(checkout) {
                    return Decision::KeepUnproven("owner_not_idle");
                }
                match world.checkout_use(checkout) {
                    CheckoutUse::Clear => Decision::Remove("pre_dispatch_leaked"),
                    CheckoutUse::InUse => Decision::KeepUnproven("checkout_in_use"),
                    CheckoutUse::Unknown => Decision::KeepUnproven("process_use_unknown"),
                }
            }
        },
    }
}
