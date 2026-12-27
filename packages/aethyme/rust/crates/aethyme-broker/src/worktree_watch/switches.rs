//! Allowing reuse, and where the watch files live.

use super::*;

/// Let this process reuse changed-path answers. A process-wide switch, not a
/// thread-local: lease scans run on worker threads, which do not inherit
/// thread-locals. Call it only from a command that reports and never decides.
pub(crate) fn allow_reuse_for_this_command() {
    REUSE_ALLOWED.store(true, Ordering::Relaxed);
}

/// The watch directory for this host user, if host state is available.
pub(crate) fn directory() -> Option<PathBuf> {
    crate::host_state::default_host_state_dir().map(|dir| dir.join(DIRECTORY))
}
