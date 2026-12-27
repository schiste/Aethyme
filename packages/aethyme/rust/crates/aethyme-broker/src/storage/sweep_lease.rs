//! The lease and deadline of a sweep.

use super::*;

pub(super) enum PreparationCacheSweepOutcome {
    Removed(u64, usize),
    Protected,
    Failed(usize),
    Stop(usize),
}

#[derive(Debug)]
pub(super) enum PreparationCacheLeaseError {
    Busy,
    Deadline,
    Unavailable(String),
}

pub(super) fn acquire_preparation_cache_lease(
    coordinator: &mut Option<crate::HostResourceCoordinator>,
    resource_db_path: &Path,
    cache_root: &Path,
    repository: &str,
    deadline: std::time::Instant,
) -> Result<crate::HostResourceGrant, PreparationCacheLeaseError> {
    if check_preparation_sweep_deadline(deadline).is_err() {
        return Err(PreparationCacheLeaseError::Deadline);
    }
    if coordinator.is_none() {
        let metadata = std::fs::symlink_metadata(resource_db_path).map_err(|error| {
            PreparationCacheLeaseError::Unavailable(format!(
                "cannot inspect host resource database {}: {error}",
                resource_db_path.display()
            ))
        })?;
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Err(PreparationCacheLeaseError::Unavailable(
                "host resource database is not a regular file".into(),
            ));
        }
        let open_wait = deadline
            .saturating_duration_since(std::time::Instant::now())
            .min(PREPARATION_COORDINATOR_OPEN_MAX_WAIT);
        if open_wait.is_zero() {
            return Err(PreparationCacheLeaseError::Deadline);
        }
        let opened =
            crate::HostResourceCoordinator::open_with_busy_timeout(resource_db_path, open_wait)
                .map_err(|error| {
                    PreparationCacheLeaseError::Unavailable(format!(
                        "cannot open host resource database: {error}"
                    ))
                })?;
        if check_preparation_sweep_deadline(deadline).is_err() {
            return Err(PreparationCacheLeaseError::Deadline);
        }
        *coordinator = Some(opened);
    }

    let request = preparation_cache_lease_request(repository, cache_root, deadline)?;
    let grant = coordinator
        .as_mut()
        .expect("the resource coordinator was opened above")
        .acquire_with_wait(&request, Duration::ZERO, |_| {})
        .map_err(|error| match error {
            crate::HostResourceError::Conflict { .. } => PreparationCacheLeaseError::Busy,
            error => PreparationCacheLeaseError::Unavailable(format!(
                "cannot acquire preparation-cache lease: {error}"
            )),
        })?;
    if check_preparation_sweep_deadline(deadline).is_err() {
        release_preparation_cache_lease(coordinator, &grant);
        return Err(PreparationCacheLeaseError::Deadline);
    }
    Ok(grant)
}

pub(super) fn preparation_cache_lease_request(
    repository: &str,
    cache_root: &Path,
    deadline: std::time::Instant,
) -> Result<crate::HostResourceRequest, PreparationCacheLeaseError> {
    if !is_lowercase_hex(repository, 64) {
        return Err(PreparationCacheLeaseError::Unavailable(
            "preparation-cache repository identity is not a lowercase SHA-256 digest".into(),
        ));
    }
    static NEXT_REQUEST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let remaining = deadline.saturating_duration_since(std::time::Instant::now());
    if remaining.is_zero() {
        return Err(PreparationCacheLeaseError::Deadline);
    }
    let remaining_seconds = remaining
        .as_secs()
        .saturating_add(if remaining.subsec_nanos() > 0 { 1 } else { 0 });
    let ttl_seconds = remaining_seconds.saturating_add(PREPARATION_LEASE_TTL_MARGIN_SECONDS);
    if ttl_seconds > HOST_RESOURCE_MAX_TTL_SECONDS {
        return Err(PreparationCacheLeaseError::Unavailable(
            "sweep deadline exceeds the host-resource lease TTL limit".into(),
        ));
    }
    let sequence = NEXT_REQUEST.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let run_id = format!("preparation-cache-gc-{}-{sequence}", std::process::id());
    let request_id = format!("{run_id}-{}", now_ms());
    let worktree_fingerprint = format!(
        "{:x}",
        Sha256::digest(cache_root.as_os_str().to_string_lossy().as_bytes())
    );
    Ok(crate::HostResourceRequest {
        schema_version: crate::HOST_RESOURCE_REQUEST_SCHEMA_VERSION,
        request_id,
        repository: repository.to_string(),
        worktree_fingerprint,
        run_id,
        ttl_seconds: ttl_seconds.max(15),
        holder_pid: Some(std::process::id()),
        // The sweep removes entries, so it also waits out every preparation
        // that shares the cache.
        resources: crate::preparation::preparation_cache_exclusive_resources(repository),
    })
}

pub(super) fn release_preparation_cache_lease(
    coordinator: &mut Option<crate::HostResourceCoordinator>,
    grant: &crate::HostResourceGrant,
) -> bool {
    let result = coordinator
        .as_mut()
        .expect("a grant must have an open coordinator")
        .release(
            &grant.lease.lease_id,
            grant.lease.generation,
            &grant.ownership_token,
        );
    let released = result.is_ok();
    crate::warn_unrecorded("release preparation-cache storage lease", result);
    released
}

pub(super) fn check_preparation_sweep_deadline(
    deadline: std::time::Instant,
) -> Result<(), StorageError> {
    if std::time::Instant::now() >= deadline {
        return Err(StorageError::Unavailable {
            reason: "preparation-cache liveness deadline elapsed".into(),
        });
    }
    Ok(())
}
