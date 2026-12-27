//! Admitting a new registration within the limit.

use super::*;

pub(crate) fn admit(
    host_database: &Path,
    planned_root: &Path,
) -> io::Result<RegistrationAdmission> {
    admit_with_limit(host_database, planned_root, MAX_RECORDS)
}

pub(super) fn admit_with_limit(
    host_database: &Path,
    planned_root: &Path,
    limit: usize,
) -> io::Result<RegistrationAdmission> {
    admit_with_limit_and_wait(host_database, planned_root, limit, REGISTRATION_LOCK_WAIT)
}

pub(super) fn admit_with_limit_and_wait(
    host_database: &Path,
    planned_root: &Path,
    limit: usize,
    wait: Duration,
) -> io::Result<RegistrationAdmission> {
    let root = crate::broker::lifecycle::canonical_prefix(planned_root).map_err(invalid)?;
    registry_outside_root(host_database, &root)?;
    let exclusion = registration_lock(host_database, wait)?;
    let mut connection = open_registry(host_database, true)?;
    maintain_capacity(&mut connection, &record_key(&root), limit)?;
    let existing_payload = retained_registration(&connection, &root)?;
    if let Some(payload) = &existing_payload {
        validate_retained_registration(&root, payload)?;
    }
    Ok(RegistrationAdmission {
        root,
        existing_payload,
        connection,
        _exclusion: exclusion,
    })
}
