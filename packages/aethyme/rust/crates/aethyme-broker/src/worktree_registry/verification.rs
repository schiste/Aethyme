//! Verifying that a registration is still the one recorded.

use super::*;

/// Verify that a bound repository root still has its exact retained
/// registration. This is read-only: an absent or damaged record is a refusal,
/// never an invitation to recreate ownership from the current environment.
pub(crate) fn verify_exact_registration(
    host_database: &Path,
    root: &Path,
    marker: &WorktreeRootMarker,
    source: WorktreeRootSource,
) -> io::Result<()> {
    let registered_source = registered_source(host_database, root, marker)?;
    if registered_source != source {
        return Err(invalid("retained root source differs from binding"));
    }
    Ok(())
}

/// Prove a bound root by its stable volume rather than its device number.
/// Retained validation has already compared a saved UUID with the live volume,
/// so what remains is that the record saved one: a record without a UUID can
/// only speak for the device number it saw.
pub(crate) fn verify_registration_saved_root_volume(
    host_database: &Path,
    root: &Path,
    marker: &WorktreeRootMarker,
) -> io::Result<()> {
    let connection = open_registry(host_database, false)?;
    let payload = retained_registration(&connection, root)?
        .ok_or_else(|| invalid("bound root has no retained registry record"))?;
    let record = validate_retained_registration(root, &payload)?;
    marker_owner_matches(&record, marker)?;
    let saved_volume = record
        .identity
        .as_ref()
        .and_then(|identity| identity.volume_uuid)
        .filter(|uuid| uuid.iter().any(|byte| *byte != 0));
    if saved_volume.is_none() {
        return Err(invalid("retained root record saved no volume UUID"));
    }
    Ok(())
}

pub(crate) fn registered_source(
    host_database: &Path,
    root: &Path,
    marker: &WorktreeRootMarker,
) -> io::Result<WorktreeRootSource> {
    // A bound repository needs only its exact retained row. A host-wide
    // inventory here would make an unrelated damaged registration prevent
    // this repository from opening, even though the inventory remains
    // bounded and is still used for global discovery/GC.
    let connection = open_registry(host_database, false)?;
    let payload = retained_registration(&connection, root)?
        .ok_or_else(|| invalid("bound root has no retained registry record"))?;
    let record = validate_retained_registration(root, &payload)?;
    if record.root != root
        || record.repository_key != marker.repository_key
        || record.repository_root != marker.repository_root
    {
        return Err(invalid("retained root registration differs from marker"));
    }
    marker_owner_matches(&record, marker)?;
    Ok(record.source)
}
