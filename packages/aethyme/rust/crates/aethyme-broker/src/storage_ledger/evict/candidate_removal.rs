//! Removing a candidate, under its lease when it has one.

use super::*;

/// Remove a candidate under its class's protection against a live user:
/// - a gate cache entry: the gate cache's exclusive lease
///   (`managed_cache_lease_name`) is acquired first, held across the rename
///   and the deletion, and released on every path; if a gate holds it, the
///   entry stays;
/// - every other removable class has no lease: the entry is renamed out of
///   its live location atomically first, so a process that opens it after
///   the rename finds it absent (and rebuilds), never half deleted.
///
/// `Ok(false)` when `deadline` interrupted the deletion after the rename:
/// the remainder is left aside for the worker's sweep. `Err` says why it
/// stayed.
pub fn remove_protected(
    candidate: &Candidate,
    registry: &Path,
    beat: &mut dyn FnMut(),
    deadline: Option<Instant>,
) -> Result<bool, String> {
    if candidate.class != Class::GateCache {
        return remove(candidate, beat, deadline).map_err(|error| error.to_string());
    }
    let mut parts = candidate.relative.splitn(3, '/');
    let (Some(_), Some(repository), Some(key)) = (parts.next(), parts.next(), parts.next()) else {
        return Err("not a gate cache entry".into());
    };
    with_gate_cache_lease(registry, repository, key, || {
        remove(candidate, beat, deadline).map_err(|error| error.to_string())
    })?
}

/// Run `work` while holding the gate cache `<repository>/<key>`'s exclusive
/// lease (`managed_cache_lease_name`), released on every path. `Err` when
/// the registry cannot be read or a gate holds the lease: `work` did not run.
pub fn with_gate_cache_lease<T>(
    registry: &Path,
    repository: &str,
    key: &str,
    work: impl FnOnce() -> T,
) -> Result<T, String> {
    // `open` would create a missing registry: a lease there proves nothing.
    if !registry.is_file() {
        return Err("the lease registry cannot be read".into());
    }
    let mut coordinator =
        crate::HostResourceCoordinator::open(registry).map_err(|error| error.to_string())?;
    let request = crate::HostResourceRequest {
        schema_version: crate::HOST_RESOURCE_REQUEST_SCHEMA_VERSION,
        request_id: format!(
            "storage-gate-cache-{}-{}-{key}",
            std::process::id(),
            super::super::now_ms()
        ),
        repository: repository.to_string(),
        worktree_fingerprint: "storage".into(),
        run_id: format!("storage-{}", std::process::id()),
        ttl_seconds: 300,
        holder_pid: Some(std::process::id()),
        resources: vec![crate::HostResourceRequirement {
            key: "managed_cache".into(),
            resource: crate::HostResourceKind::ExclusiveKey {
                name: crate::gates::managed_cache_lease_name(repository, key),
            },
        }],
    };
    let grant = coordinator
        .acquire(&request)
        .map_err(|error| format!("a gate holds it ({error})"))?;
    let done = work();
    crate::warn_unrecorded(
        "release the gate cache lease the storage worker took",
        coordinator.release(
            &grant.lease.lease_id,
            grant.lease.generation,
            &grant.ownership_token,
        ),
    );
    Ok(done)
}

/// Remove a candidate: renamed aside first (so a half-removed tree is never
/// mistaken for a valid one), then deleted without following links;
/// `Ok(false)` when `deadline` stopped the deletion (the renamed remainder
/// is swept by [`sweep_aside`] on the next pass).
pub fn remove(
    candidate: &Candidate,
    beat: &mut dyn FnMut(),
    deadline: Option<Instant>,
) -> std::io::Result<bool> {
    let path = candidate.path();
    let aside = candidate.root.join(format!(
        ".aethyme-storage-evicting-{}-{}",
        std::process::id(),
        super::super::now_ms()
    ));
    fs::rename(&path, &aside)?;
    delete_tree(&aside, beat, deadline)
}

/// Delete a tree bottom up, never following a link, refreshing `beat` at
/// least every second; `Ok(false)` when `deadline` passed first.
pub fn delete_tree(
    path: &Path,
    beat: &mut dyn FnMut(),
    deadline: Option<Instant>,
) -> std::io::Result<bool> {
    delete_tree_measured(path, beat, deadline).map(|(done, _)| done)
}
