//! Creating a session's scratch directory.

use super::*;

/// The container inside the pool `pool_fd`, verified: a real, private,
/// marked directory owned by this user, on the pool's device.
pub(super) fn open_container(pool_fd: RawFd, pool_device: u64) -> Result<OwnedFd, Refusal> {
    let container =
        openat_dir_nofollow(pool_fd, SCRATCH_CONTAINER).map_err(|error| open_refusal(&error))?;
    let stat = fstat(container.as_raw_fd())
        .map_err(|error| Refusal::Failed(MoveFailure::io(MoveStep::Open, &error)))?;
    if !private_directory(&stat) || !marker_matches(container.as_raw_fd()) {
        return Err(Refusal::ForeignContainer);
    }
    #[allow(clippy::unnecessary_cast)]
    let container_device = stat.st_dev as u64;
    if container_device != pool_device {
        return Err(Refusal::CrossesDevice);
    }
    Ok(container)
}

/// Create a fresh scratch directory for `session_id` in the pool `pool`
/// (mode 0700), creating the marked container when it is absent, and return
/// what to record. Refuses a pool path with a link in it, a foreign
/// container, or an entry on another device.
pub(crate) fn create(pool: &Path, session_id: i64) -> Result<ScratchRecord, String> {
    let _span = crate::phase_telemetry::span("session_scratch_create");
    let pool = std::fs::canonicalize(pool)
        .map_err(|error| format!("cannot resolve the pool {}: {error}", pool.display()))?;
    let pool_fd = open_path_without_links(&pool).map_err(|refusal| {
        format!(
            "the pool {} is refused ({})",
            pool.display(),
            refusal.code()
        )
    })?;
    #[allow(clippy::unnecessary_cast)]
    let pool_device = fstat(pool_fd.as_raw_fd())
        .map_err(|error| error.to_string())?
        .st_dev as u64;
    let name = c_name(SCRATCH_CONTAINER).map_err(|error| error.to_string())?;
    // SAFETY: `name` is NUL-terminated and `pool_fd` is open.
    let created_container =
        match checked(unsafe { libc::mkdirat(pool_fd.as_raw_fd(), name.as_ptr(), 0o700) }) {
            Ok(_) => true,
            Err(error) if error.raw_os_error() == Some(libc::EEXIST) => false,
            Err(error) => return Err(format!("cannot create the scratch container: {error}")),
        };
    if created_container {
        let container = openat_dir_nofollow(pool_fd.as_raw_fd(), SCRATCH_CONTAINER)
            .map_err(|error| format!("the scratch container is not a real directory: {error}"))?;
        let stat = fstat(container.as_raw_fd()).map_err(|error| error.to_string())?;
        if !private_directory(&stat) {
            return Err(
                "the scratch container is not a private directory owned by this user".into(),
            );
        }
        write_marker(container.as_raw_fd())?;
    }
    let container = open_container(pool_fd.as_raw_fd(), pool_device)
        .map_err(|refusal| format!("the scratch container is refused ({})", refusal.code()))?;
    let created_ms = crate::clock::epoch_ms();
    for attempt in 0..CREATE_ATTEMPTS {
        let entry = entry_name(session_id, created_ms, attempt);
        let c_entry = c_name(&entry).map_err(|error| error.to_string())?;
        // SAFETY: `c_entry` is NUL-terminated and `container` is open.
        match checked(unsafe { libc::mkdirat(container.as_raw_fd(), c_entry.as_ptr(), 0o700) }) {
            Ok(_) => {}
            Err(error) if error.raw_os_error() == Some(libc::EEXIST) => continue,
            Err(error) => return Err(format!("cannot create the scratch directory: {error}")),
        }
        let stat = fstatat_nofollow(container.as_raw_fd(), &entry)
            .map_err(|error| format!("cannot inspect the new scratch directory: {error}"))?;
        #[allow(clippy::unnecessary_cast)]
        let (device, inode) = (stat.st_dev as u64, stat.st_ino as u64);
        if !is_directory(&stat) || device != pool_device {
            return Err(
                "the new scratch directory is not a real directory on the pool's device".into(),
            );
        }
        crate::phase_telemetry::add("session_scratch_created", Duration::ZERO);
        return Ok(ScratchRecord {
            session_id,
            pool,
            entry,
            device,
            inode,
            created_ms,
            superseded: false,
            keep: None,
            attempts: 0,
        });
    }
    Err("no free scratch directory name".into())
}
