//! The one-worker-per-repository lock.

use super::*;

pub(in super::super) fn artifact_sweep_worker_lock_file(
    main_root: &Path,
) -> Result<std::fs::File, BrokerOpError> {
    let path = artifact_sweep_worker_lock_path(main_root)?;
    let file =
        crate::file_lock::open_lock_file(&path).map_err(|source| crate::BrokerError::Io {
            path: path.clone(),
            source,
        })?;
    let named = std::fs::symlink_metadata(&path).map_err(|source| crate::BrokerError::Io {
        path: path.clone(),
        source,
    })?;
    let opened = file.metadata().map_err(|source| crate::BrokerError::Io {
        path: path.clone(),
        source,
    })?;
    if !named.file_type().is_file() || !opened.file_type().is_file() {
        return Err(worker_path_error(
            &path,
            "worker lock path changed while it was opened",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if named.dev() != opened.dev()
            || named.ino() != opened.ino()
            || named.nlink() != 1
            || opened.nlink() != 1
        {
            return Err(worker_path_error(
                &path,
                "worker lock path changed while it was opened",
            ));
        }
    }
    Ok(file)
}

/// Try to become the one process allowed to schedule or run continuation.
/// The detached worker's singleton lock, after waiting out the launcher's
/// handoff: `attempts` tries `poll` apart. `None` when another worker keeps
/// it, counted as `artifact_worker_already_active`; that worker serves the
/// backlog, so the caller exits successfully.
pub(crate) fn take_artifact_sweep_worker_lock_after_handoff(
    main_root: &Path,
    attempts: usize,
    poll: Duration,
) -> Result<Option<crate::file_lock::ExclusiveFileLock>, BrokerOpError> {
    for attempt in 0..attempts {
        if let Some(lock) = try_artifact_sweep_worker_lock(main_root)? {
            return Ok(Some(lock));
        }
        if attempt + 1 < attempts {
            std::thread::sleep(poll);
        }
    }
    crate::phase_telemetry::add("artifact_worker_already_active", Duration::ZERO);
    Ok(None)
}

pub(crate) fn try_artifact_sweep_worker_lock(
    main_root: &Path,
) -> Result<Option<crate::file_lock::ExclusiveFileLock>, BrokerOpError> {
    let file = artifact_sweep_worker_lock_file(main_root)?;
    crate::file_lock::ExclusiveFileLock::try_acquire(file).map_err(|source| {
        crate::BrokerError::Io {
            path: main_root.join(ARTIFACT_SWEEP_WORKER_LOCK_RELPATH),
            source,
        }
        .into()
    })
}

#[cfg(test)]
thread_local! {
    /// Test seam: a hard steady retry is set between a worker run's slices,
    /// as another lane would set one mid-run.
    pub(crate) static HARD_RETRY_BETWEEN_SLICES: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
}

/// Worker entry acquires the same lock before Broker::open, so its open-time
/// maintenance cannot overlap another worker or create an ordinary inline
/// sweep ahead of cache-only continuation.
#[cfg(test)]
pub(crate) fn acquire_artifact_sweep_worker_lock(
    main_root: &Path,
) -> Result<crate::file_lock::ExclusiveFileLock, BrokerOpError> {
    let file = artifact_sweep_worker_lock_file(main_root)?;
    crate::file_lock::ExclusiveFileLock::acquire(file).map_err(|source| {
        crate::BrokerError::Io {
            path: main_root.join(ARTIFACT_SWEEP_WORKER_LOCK_RELPATH),
            source,
        }
        .into()
    })
}
