//! Liveness deadlines and files.

use super::*;

/// Renew the shared-cache lease around a clone that can take many seconds
/// (no heartbeat runs outside a step's command). A
/// failure changes nothing: the lease is then judged where it always was.
pub(super) fn renew_cache_lease_best_effort(
    coordinator: &mut Option<HostResourceCoordinator>,
    grant: &mut Option<crate::HostResourceGrant>,
) {
    if let (Some(coordinator), Some(grant)) = (coordinator.as_mut(), grant.as_mut())
        && let Ok(lease) = coordinator.renew(
            &grant.lease.lease_id,
            grant.lease.generation,
            &grant.ownership_token,
            PREPARATION_LEASE_TTL_SECONDS,
        )
    {
        grant.lease = lease;
    }
}

pub(super) fn check_liveness_deadline(deadline: Option<Instant>) -> Result<(), PreparationError> {
    if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
        return Err(PreparationError::LivenessDeadlineElapsed);
    }
    Ok(())
}

pub(super) fn open_liveness_file(path: &Path) -> Result<std::fs::File, std::io::Error> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    options.open(path)
}

pub(super) fn same_regular_file_version(left: &fs::Metadata, right: &fs::Metadata) -> bool {
    if !left.is_file()
        || !right.is_file()
        || left.len() != right.len()
        || left.modified().ok() != right.modified().ok()
    {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if left.dev() != right.dev()
            || left.ino() != right.ino()
            || left.ctime() != right.ctime()
            || left.ctime_nsec() != right.ctime_nsec()
        {
            return false;
        }
    }
    true
}
