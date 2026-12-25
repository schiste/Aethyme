//! Reading the environment variables that simulate free space.

use super::*;

pub(super) fn simulated_available_bytes(repository: &std::path::Path) -> Option<u64> {
    simulated_available_bytes_from(
        std::env::var_os(TEST_AVAILABLE_BYTES_ENV).as_deref(),
        repository,
    )
}

pub(super) fn simulated_available_inodes(repository: &std::path::Path) -> Option<u64> {
    simulated_available_inodes_from(
        std::env::var_os(TEST_AVAILABLE_INODES_ENV).as_deref(),
        repository,
    )
}

pub(super) fn simulated_available_inodes_from(
    value: Option<&std::ffi::OsStr>,
    repository: &std::path::Path,
) -> Option<u64> {
    let inodes = value?.to_str()?.trim().parse().ok()?;
    crate::host_state::path_is_ephemeral(repository).then_some(inodes)
}

/// [`simulated_available_bytes`] with the environment value supplied, so the
/// narrowing is tested without mutating the process environment.
///
/// A value of `@<file>` reads the byte count from that file on every call,
/// so a test's gate command can lower the reading while it runs (#288).
pub(super) fn simulated_available_bytes_from(
    value: Option<&std::ffi::OsStr>,
    repository: &std::path::Path,
) -> Option<u64> {
    let value = value?.to_str()?.trim();
    let bytes = match value.strip_prefix('@') {
        Some(file) => std::fs::read_to_string(file).ok()?.trim().parse().ok()?,
        None => value.parse().ok()?,
    };
    crate::host_state::path_is_ephemeral(repository).then_some(bytes)
}
