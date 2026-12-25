//! The store's cap and idleness.

use super::*;

/// Record `max_bytes` as the shared store's cap (zero means the default).
pub(crate) fn write_store_cap(packages_dir: &Path, max_bytes: u64) -> io::Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(packages_dir)?;
    std::io::Write::write_all(&mut file, max_bytes.to_string().as_bytes())?;
    file.persist(packages_dir.join(STORE_CAP_FILE))
        .map_err(|error| error.error)?;
    Ok(())
}

/// The cap a sweep applies to `<repository>/packages`: the recorded
/// configured value, or [`DEFAULT_PACKAGE_STORE_MAX_BYTES`] when none is
/// recorded, it is unreadable, or it is zero.
pub(crate) fn store_cap(packages_dir: &Path) -> u64 {
    fs::read_to_string(packages_dir.join(STORE_CAP_FILE))
        .ok()
        .and_then(|text| text.trim().parse::<u64>().ok())
        .filter(|bytes| *bytes > 0)
        .unwrap_or(DEFAULT_PACKAGE_STORE_MAX_BYTES)
}

/// Whether the shared store at `packages_dir` has been unused for
/// [`PACKAGE_STORE_IDLE_AFTER`] at `now`, judged by its cap record, which
/// every preparation using the store rewrites. A store without a readable
/// record (written before the record existed) is never idle.
pub(crate) fn store_idle(packages_dir: &Path, now: std::time::SystemTime) -> bool {
    fs::metadata(packages_dir.join(STORE_CAP_FILE))
        .and_then(|metadata| metadata.modified())
        .ok()
        .and_then(|modified| now.duration_since(modified).ok())
        .is_some_and(|age| age >= PACKAGE_STORE_IDLE_AFTER)
}

pub(crate) fn is_retired_store_name(name: &str) -> bool {
    name.strip_prefix(RETIRED_PACKAGE_STORE_PREFIX)
        .is_some_and(|rest| {
            !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}
