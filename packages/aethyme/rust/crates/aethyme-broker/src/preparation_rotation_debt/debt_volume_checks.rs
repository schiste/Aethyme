//! Proving the volume of a debt.

use super::*;

/// Establish, for one recovery call, whether `repository`'s rotation records
/// saved under an older identity of the live cache root still name it.
///
/// The saved identity comes from the journal root row when debt rows are
/// pending under an identity the live root no longer shows (`pending_root`):
/// then the proof is required, and a failed one stops recovery with
/// [`DEBT_REPROOF_REFUSED`] and the failed condition. Otherwise a proof is
/// attempted only when an in-cache record of this repository actually names
/// the saved identity of its debt binding (stage proofs can outlive a
/// completed journal row); a failed attempt sets nothing but its condition,
/// which [`unproven_renumbered_record`] reports if a record needs it. A
/// journaled debt whose identity matches the live root exactly is checked
/// against its recorded UUID (a different disk in the same slot can show the
/// same device number and inode) and gains an `observed` binding if it has
/// none. Nothing is counted as re-proven unless a proof is established.
pub(super) fn prove_renumbered_debt_volume(
    cache_root: &Path,
    resource_db: &Path,
    repository: &str,
    live: &DirectoryIdentity,
    live_bytes: &[u8],
    pending_root: Option<&PendingRenumberedRoot>,
    payload: Option<&[u8]>,
) -> io::Result<VolumeProof> {
    let _span = crate::phase_telemetry::span("preparation_rotation_debt_volume_proof");
    let required = pending_root.is_some();
    let binding = match super::super::rotation_journal::debt_volume_binding(
        resource_db,
        cache_root,
        repository,
    ) {
        Ok(binding) => binding,
        // Never fall back to a weaker rule past a binding that might
        // have refused.
        Err(_) if required => {
            return Err(debt_reproof_refusal(BINDING_UNREADABLE, None));
        }
        Err(_) => None,
    }
    // A binding of an earlier debt of this repository says nothing
    // about the debt journaled now.
    .filter(|binding| payload.is_none_or(|payload| binding.names_payload(payload)));
    let (saved_bytes, root_volume) = match pending_root {
        Some(root) => (root.saved_bytes.clone(), root.bound_volume),
        None => {
            if let Some(payload) = payload {
                if payload_cache_root_bytes(payload).as_deref() == Some(live_bytes) {
                    exact_debt_volume(
                        cache_root,
                        resource_db,
                        repository,
                        live,
                        payload,
                        binding.as_ref(),
                    )?;
                }
                // A journaled debt naming another identity than an exactly
                // matching root row is refused by `from_journal_payload`.
                return Ok(VolumeProof::default());
            }
            let Some(binding) = binding.as_ref() else {
                return Ok(VolumeProof::default());
            };
            if binding.root_identity == live_bytes
                || !in_cache_records_name(cache_root, repository, &binding.root_identity)
            {
                return Ok(VolumeProof::default());
            }
            (binding.root_identity.clone(), None)
        }
    };
    let saved = match pending_root {
        Some(root) => root.saved.clone(),
        None => match decode_directory_identity(&saved_bytes) {
            Ok(saved) => saved,
            Err(_) => {
                return Ok(VolumeProof {
                    renumbered: None,
                    unproven: Some(SAVED_IDENTITY_MALFORMED),
                });
            }
        },
    };
    let debt_binding = binding
        .as_ref()
        .filter(|binding| binding.root_identity == saved_bytes);
    let debt_volume = debt_binding.map(|binding| binding.volume_uuid);
    let live_volume_identity =
        crate::volume_identity::volume_identity(cache_root, live.device, live.inode);
    let live_volume = live_volume_identity.uuid();
    let marker = if debt_volume.is_none() && root_volume.is_none() && live_volume.is_some() {
        root_marker_evidence(cache_root).ok().flatten()
    } else {
        None
    };
    let decided = renumbered_debt_decision(
        &saved,
        live,
        debt_volume,
        root_volume,
        live_volume,
        marker.as_ref(),
        &canonical_coordinator_path(resource_db),
    );
    let (rule, uuid) = match (decided, live_volume) {
        (Ok(rule), Some(uuid)) => (rule, uuid),
        (Err(condition), _) if required => {
            return Err(debt_reproof_refusal(condition, Some(live_volume_identity)));
        }
        (Err(condition), _) => {
            return Ok(VolumeProof {
                renumbered: None,
                unproven: Some(condition),
            });
        }
        // A decision never accepts without a live UUID.
        (Ok(_), None) => return Ok(VolumeProof::default()),
    };
    // Make what proved the volume durable before any record is acted on: the
    // root binding lets the root row move on once the last debt completes,
    // and the live key proves records written under it after another
    // renumber. Without them a later pass could not finish what this one
    // starts, so a failed write refuses here.
    let refuse_unrecorded = |required: bool| -> io::Result<VolumeProof> {
        if required {
            Err(debt_reproof_refusal(PROOF_UNRECORDED, None))
        } else {
            Ok(VolumeProof {
                renumbered: None,
                unproven: Some(PROOF_UNRECORDED),
            })
        }
    };
    if required && root_volume.is_none() {
        let bound = super::super::rotation_journal::bind_root_volume(
            resource_db,
            cache_root,
            &saved_bytes,
            &saved_bytes,
            uuid,
            rule,
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |elapsed| elapsed.as_millis() as i64),
        );
        if !matches!(bound, Ok(true)) {
            return refuse_unrecorded(required);
        }
    }
    if !matches!(
        super::super::rotation_journal::record_volume_key(
            resource_db,
            cache_root,
            &filesystem_key_text(live),
            uuid,
        ),
        Ok(true)
    ) {
        return refuse_unrecorded(required);
    }
    if let (Some(payload), None) = (payload, debt_volume) {
        match super::super::rotation_journal::bind_debt_volume(
            resource_db,
            cache_root,
            repository,
            payload,
            &saved_bytes,
            uuid,
            rule,
        ) {
            Ok(true) => crate::phase_telemetry::add(
                "preparation_rotation_debt_volume_recorded",
                Duration::ZERO,
            ),
            Ok(false) => {}
            Err(error) => crate::warn_unrecorded::<(), _>(
                "record the preparation rotation debt volume",
                Err(error),
            ),
        }
    }
    // Report the rule that originally proved the volume: a binding written
    // after a root-binding or marker proof keeps that rule.
    let reported = match debt_binding {
        Some(binding) if binding.rule != super::super::rotation_journal::ROOT_VOLUME_OBSERVED => {
            binding.rule.as_str()
        }
        _ => rule,
    };
    crate::phase_telemetry::add("preparation_rotation_debt_volume_reproved", Duration::ZERO);
    crate::phase_telemetry::add(
        match reported {
            DEBT_REPROOF_VOLUME_UUID => "preparation_rotation_debt_volume_reproved_volume_uuid",
            DEBT_REPROOF_ROOT_BINDING => {
                "preparation_rotation_debt_volume_reproved_root_volume_binding"
            }
            _ => "preparation_rotation_debt_volume_reproved_legacy_root_marker_nonce",
        },
        Duration::ZERO,
    );
    // Keys an earlier re-proven recovery wrote records under, bound to this
    // same volume UUID. Unreadable keys only make the proof narrower.
    let volume = super::super::rotation_journal::volume_keys(resource_db, cache_root, uuid)
        .unwrap_or_default()
        .iter()
        .filter_map(|key| parse_filesystem_key(key))
        .fold(
            RenumberedVolume::new(&saved, live),
            RenumberedVolume::with_key,
        );
    Ok(VolumeProof {
        renumbered: Some(volume),
        unproven: None,
    })
}

/// A journaled debt whose saved cache-root identity equals the live one.
/// When a UUID was recorded for it and the live UUID is known, they must be
/// equal; otherwise the debt gains an `observed` binding, but only while the
/// journal root row is bound to the same live UUID (the root re-proof has
/// already refused a root row bound to another one), so a different disk in
/// the same slot never has its UUID recorded for this debt.
fn exact_debt_volume(
    cache_root: &Path,
    resource_db: &Path,
    repository: &str,
    live: &DirectoryIdentity,
    payload: &[u8],
    binding: Option<&super::super::rotation_journal::DebtVolumeBinding>,
) -> io::Result<()> {
    let live_volume_identity =
        crate::volume_identity::volume_identity(cache_root, live.device, live.inode);
    let Some(uuid) = live_volume_identity.uuid() else {
        return Ok(());
    };
    match binding {
        Some(binding) if binding.volume_uuid != uuid => {
            Err(debt_reproof_refusal(DEBT_VOLUME_DIFFERS, None))
        }
        Some(_) => Ok(()),
        None => {
            let root_bound =
                super::super::rotation_journal::root_volume_state(resource_db, cache_root)
                    .ok()
                    .flatten()
                    .and_then(|state| state.bound_volume);
            if root_bound == Some(uuid) {
                bind_observed_debt_volume(resource_db, cache_root, repository, payload, live, uuid);
            }
            Ok(())
        }
    }
}
