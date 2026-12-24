//! The host probe that reads the running system.

pub(crate) struct SystemHost;

#[cfg(unix)]
pub(super) fn tty_idle_ms(tty: &str) -> Option<i64> {
    use std::os::unix::fs::MetadataExt;
    if tty.is_empty() || tty == "??" || tty == "?" || tty.contains("..") {
        return None;
    }
    let metadata = std::fs::metadata(std::path::Path::new("/dev").join(tty)).ok()?;
    let last = metadata.atime().max(metadata.mtime());
    let now = i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_secs(),
    )
    .ok()?;
    Some(now.saturating_sub(last).max(0).saturating_mul(1000))
}

#[cfg(not(unix))]
pub(super) fn tty_idle_ms(_tty: &str) -> Option<i64> {
    None
}
