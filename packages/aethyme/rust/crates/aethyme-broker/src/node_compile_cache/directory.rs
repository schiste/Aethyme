//! The cache's days and private directory.

use super::*;

/// Whether the cache directory child `name` (`d<days since the epoch>`) is
/// for a UTC day before the one `now_ms` falls in: `Some(false)` for today's
/// or a later day's, `None` when `name` is not a day directory's name.
pub(crate) fn past_day(name: &str, now_ms: u64) -> Option<bool> {
    let digits = name.strip_prefix('d')?;
    if digits.is_empty() || digits.len() > 12 || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let day: u64 = digits.parse().ok()?;
    Some(day < now_ms / (SECONDS_PER_DAY * 1_000))
}

#[cfg(unix)]
pub(super) fn create_private_directory(directory: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt as _;

    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(directory)
}

#[cfg(not(unix))]
pub(super) fn create_private_directory(directory: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(directory)
}
