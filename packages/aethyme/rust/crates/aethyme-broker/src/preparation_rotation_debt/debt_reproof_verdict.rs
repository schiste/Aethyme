//! Whether renumbered debt is proven, and how a refusal is counted.

use super::*;

/// Decide whether the records of a rotation debt, saved under the cache-root
/// identity `saved`, name the live root `live` after a device renumber. `Ok`
/// names the rule that proves it; `Err` names the first condition that
/// failed. Every condition is needed:
/// - the live volume UUID is known (otherwise the exact comparison stays);
/// - the cache-root inode is unchanged;
/// - and the volume UUID recorded for this debt when it was journaled equals
///   the live one (`volume_uuid`), or, for a debt journaled before debt
///   bindings existed, the volume UUID recorded for the journal root row's
///   saved identity does (`root_volume_binding`), or, with neither recorded,
///   the parent root marker rule of [`renumbered_root_decision`] holds
///   (`legacy_root_marker_nonce`, with that rule's documented limits).
///
/// A recorded UUID that differs refuses outright: an older rule is never
/// consulted past a binding that names another volume.
pub(super) fn renumbered_debt_decision(
    saved: &DirectoryIdentity,
    live: &DirectoryIdentity,
    debt_volume: Option<[u8; 16]>,
    root_volume: Option<[u8; 16]>,
    live_volume: Option<[u8; 16]>,
    marker: Option<&RootMarkerEvidence>,
    coordinator_db: &Path,
) -> Result<&'static str, &'static str> {
    let Some(live_volume) = live_volume else {
        return Err(LIVE_VOLUME_UNKNOWN);
    };
    if saved.inode != live.inode {
        return Err(ROOT_INODE_DIFFERS);
    }
    if let Some(recorded) = debt_volume {
        return if recorded == live_volume {
            Ok(DEBT_REPROOF_VOLUME_UUID)
        } else {
            Err(DEBT_VOLUME_DIFFERS)
        };
    }
    match renumbered_root_decision(
        saved,
        live,
        0,
        root_volume,
        Some(live_volume),
        marker,
        coordinator_db,
    ) {
        Ok(ROOT_REPROOF_VOLUME_UUID) => Ok(DEBT_REPROOF_ROOT_BINDING),
        decided => decided,
    }
}

/// The telemetry counter for one debt re-proof refusal condition.
pub(super) fn debt_refusal_counter(condition: &str) -> &'static str {
    match condition {
        LIVE_VOLUME_UNKNOWN => "preparation_rotation_debt_volume_refused_live_volume_unknown",
        ROOT_INODE_DIFFERS => "preparation_rotation_debt_volume_refused_inode_differs",
        DEBT_VOLUME_DIFFERS => "preparation_rotation_debt_volume_refused_debt_volume_differs",
        ROOT_VOLUME_DIFFERS => "preparation_rotation_debt_volume_refused_root_volume_differs",
        NO_ROOT_MARKER => "preparation_rotation_debt_volume_refused_no_root_marker",
        MARKER_OTHER_COORDINATOR => {
            "preparation_rotation_debt_volume_refused_marker_other_coordinator"
        }
        MARKER_OTHER_SLOT => "preparation_rotation_debt_volume_refused_marker_other_slot",
        MARKER_SPLIT_FILESYSTEM => {
            "preparation_rotation_debt_volume_refused_marker_split_filesystem"
        }
        UNPROVEN_RECORD => "preparation_rotation_debt_volume_refused_unproven_record",
        BINDING_UNREADABLE => "preparation_rotation_debt_volume_refused_binding_unreadable",
        PROOF_UNRECORDED => "preparation_rotation_debt_volume_refused_proof_unrecorded",
        SAVED_IDENTITY_MALFORMED => {
            "preparation_rotation_debt_volume_refused_saved_identity_malformed"
        }
        RECORD_KEY_UNPROVEN => "preparation_rotation_debt_volume_refused_record_key_unproven",
        _ => "preparation_rotation_debt_volume_refused_other",
    }
}

/// Count one debt re-proof refusal. Called only by the recovery entry point,
/// once per refused call.
pub(super) fn count_debt_volume_refusal(condition: &'static str) {
    crate::phase_telemetry::add(
        "preparation_rotation_debt_volume_reproof_refused",
        Duration::ZERO,
    );
    crate::phase_telemetry::add(debt_refusal_counter(condition), Duration::ZERO);
}

/// The stop reason for a refused re-proof; an unknown live volume says why.
pub(super) fn debt_reproof_refusal(
    condition: &'static str,
    live_volume_identity: Option<crate::volume_identity::VolumeIdentity>,
) -> io::Error {
    let detail = match live_volume_identity {
        Some(crate::volume_identity::VolumeIdentity::Unknown(reason)) => {
            format!("{condition}: {reason}")
        }
        _ => condition.to_owned(),
    };
    debt_volume_refusal(
        condition,
        format!(
            "preparation cache root identity differs from its durable journal \
             ({DEBT_REPROOF_REFUSED}: {detail})"
        ),
    )
}
