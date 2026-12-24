//! The persisted install limit.

use super::*;

pub(super) fn read_persisted_default(host_state: Option<&Path>) -> Option<PersistedDefault> {
    let bytes = std::fs::read(host_state?.join(DEFAULT_LIMIT_FILE)).ok()?;
    serde_json::from_slice::<PersistedDefault>(&bytes)
        .ok()
        .filter(|persisted| (1..=INSTALL_CAP_MAX).contains(&persisted.limit))
}

pub(super) fn write_persisted_default(
    host_state: &Path,
    persisted: &PersistedDefault,
) -> std::io::Result<()> {
    let bytes = serde_json::to_vec(persisted).map_err(std::io::Error::other)?;
    let mut file = tempfile::NamedTempFile::new_in(host_state)?;
    std::io::Write::write_all(&mut file, &bytes)?;
    file.persist(host_state.join(DEFAULT_LIMIT_FILE))
        .map_err(|error| error.error)?;
    Ok(())
}
