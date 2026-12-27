//! Re-proving the cache root against the journal.

use super::*;

/// The marker saves the canonical host-resource database path; resolve the
/// directory part the same way (the database file itself may not exist yet).
pub(super) fn canonical_coordinator_path(resource_db: &Path) -> PathBuf {
    if let Ok(canonical) = std::fs::canonicalize(resource_db) {
        return canonical;
    }
    match (resource_db.parent(), resource_db.file_name()) {
        (Some(parent), Some(name)) => std::fs::canonicalize(parent)
            .map(|parent| parent.join(name))
            .unwrap_or_else(|_| resource_db.to_path_buf()),
        _ => resource_db.to_path_buf(),
    }
}

fn root_reproof_refusal(
    condition: &str,
    live_volume_identity: crate::volume_identity::VolumeIdentity,
) -> io::Error {
    crate::phase_telemetry::add("preparation_rotation_root_reproof_refused", Duration::ZERO);
    let detail = match live_volume_identity {
        crate::volume_identity::VolumeIdentity::Unknown(reason) => format!("{condition}: {reason}"),
        crate::volume_identity::VolumeIdentity::Known(_) => condition.to_owned(),
    };
    invalid_record(&format!(
        "preparation cache root identity differs from its durable journal \
         ({ROOT_REPROOF_REFUSED}: {detail})"
    ))
}

/// The journal root row names an older identity of the live cache root while
/// debt rows are still pending under it. Those rows, and every record of
/// their debts, keep naming the saved identity until each debt completes, so
/// the row is not rewritten; recovery addresses the journal through
/// `saved_bytes` once `prove_renumbered_debt_volume` proved the volume.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PendingRenumberedRoot {
    pub(super) saved_bytes: Vec<u8>,
    pub(super) saved: DirectoryIdentity,
    /// Volume UUID recorded for exactly `saved_bytes`, if any.
    pub(super) bound_volume: Option<[u8; 16]>,
}

/// Before the journal is read, re-prove a root row whose saved identity
/// names an old device number, and record the root's stable volume UUID. A
/// clean row is left to the journal's own reset; a matching row gains a
/// volume binding, or is refused when its recorded UUID names another volume.
/// A row with pending debt rows is returned for the debt-level re-proof
/// instead. A refused re-proof stops recovery, naming the failed condition.
pub(super) fn reconcile_journal_root_volume(
    cache_root: &Path,
    resource_db: &Path,
    live: &DirectoryIdentity,
    live_bytes: &[u8],
) -> io::Result<Option<PendingRenumberedRoot>> {
    // A journal that cannot be read here is left to `load_record`, which
    // reports it exactly as before.
    let Ok(Some(state)) =
        super::super::rotation_journal::root_volume_state(resource_db, cache_root)
    else {
        return Ok(None);
    };
    let live_volume_identity =
        crate::volume_identity::volume_identity(cache_root, live.device, live.inode);
    let live_volume = live_volume_identity.uuid();
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64);
    if state.saved_identity == live_bytes {
        if let Err(condition) = exact_root_volume_decision(state.bound_volume, live_volume) {
            return Err(root_reproof_refusal(condition, live_volume_identity));
        }
        if let (Some(uuid), None) = (live_volume, state.bound_volume) {
            crate::warn_unrecorded(
                "record the preparation cache root volume",
                super::super::rotation_journal::bind_root_volume(
                    resource_db,
                    cache_root,
                    &state.saved_identity,
                    live_bytes,
                    uuid,
                    super::super::rotation_journal::ROOT_VOLUME_OBSERVED,
                    now_ms,
                ),
            );
        }
        return Ok(None);
    }
    if state.clean {
        return Ok(None);
    }
    let Ok(saved) = decode_directory_identity(&state.saved_identity) else {
        return Ok(None);
    };
    if state.debt_rows != 0 {
        return Ok(Some(PendingRenumberedRoot {
            saved_bytes: state.saved_identity,
            saved,
            bound_volume: state.bound_volume,
        }));
    }
    let marker = root_marker_evidence(cache_root).ok().flatten();
    match renumbered_root_decision(
        &saved,
        live,
        state.debt_rows,
        state.bound_volume,
        live_volume,
        marker.as_ref(),
        &canonical_coordinator_path(resource_db),
    ) {
        Ok(rule) => {
            let Some(uuid) = live_volume else {
                return Ok(None);
            };
            match super::super::rotation_journal::bind_root_volume(
                resource_db,
                cache_root,
                &state.saved_identity,
                live_bytes,
                uuid,
                rule,
                now_ms,
            ) {
                // The binding row records `rule` and when it was accepted.
                Ok(true) => crate::phase_telemetry::add(
                    "preparation_rotation_root_reproved",
                    Duration::ZERO,
                ),
                // The row moved on meanwhile: `load_record` judges what is there now.
                Ok(false) => {}
                Err(error) => crate::warn_unrecorded::<(), _>(
                    "re-prove the preparation cache root",
                    Err(error),
                ),
            }
            Ok(None)
        }
        Err(condition) => Err(root_reproof_refusal(condition, live_volume_identity)),
    }
}
