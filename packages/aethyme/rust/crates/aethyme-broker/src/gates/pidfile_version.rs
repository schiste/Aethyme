//! Confirmed absence and pid file versions.

use super::*;

pub(crate) fn confirmed_absent_until(
    path: &Path,
    expired: &mut impl FnMut() -> bool,
) -> Option<bool> {
    if expired() {
        return None;
    }
    let absent = matches!(
        std::fs::symlink_metadata(path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound
    );
    (!expired()).then_some(absent)
}

pub(super) const GATE_PIDFILE_READ_LIMIT_BYTES: usize = 64 * 1024;

pub(crate) fn same_gate_file_version(left: &std::fs::Metadata, right: &std::fs::Metadata) -> bool {
    if !left.is_file()
        || !right.is_file()
        || left.len() != right.len()
        || left
            .modified()
            .ok()
            .zip(right.modified().ok())
            .is_none_or(|(left, right)| left != right)
    {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        left.dev() == right.dev()
            && left.ino() == right.ino()
            && left.ctime() == right.ctime()
            && left.ctime_nsec() == right.ctime_nsec()
    }
    #[cfg(not(unix))]
    {
        true
    }
}
