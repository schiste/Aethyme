//! Removing expired gate caches.

use super::*;

/// What removing one candidate achieved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GateCacheReclaim {
    /// Removed; the bytes were measured immediately before removal.
    Removed(u64),
    /// Already gone. Nothing was freed by this run.
    Gone,
    /// The deadline passed mid-removal. The entry was already renamed aside
    /// as an interrupted rotation under this process's pid, so no gate will
    /// use it again and the next plan proposes the remainder.
    Interrupted,
}

/// Remove one reviewed candidate using an explicit location and registry,
/// re-proving at the moment of removal that no gate is using it.
///
/// The plan may be minutes old. So the entry's own lease is *taken* -- a gate
/// that starts now waits for it rather than racing the removal -- and the
/// pidfiles and owner locks are read again under it. A live entry is then
/// renamed aside, exactly as a gate rotates an oversized cache, and the lease
/// is released before the slow part: the next gate gets a fresh directory at
/// once instead of waiting minutes for an unlink.
pub(crate) fn reclaim_in(
    main_root: &Path,
    location: &GateCacheLocation,
    candidate: &GcGateCacheCandidate,
    deadline: Option<Instant>,
) -> Result<GateCacheReclaim, String> {
    let registry = location
        .registry
        .as_deref()
        .ok_or_else(|| "the host resource registry cannot be located".to_string())?;
    let mut components = Path::new(&candidate.entry).components();
    let single =
        matches!(components.next(), Some(Component::Normal(_))) && components.next().is_none();
    let path = location.root.join(&candidate.entry);
    if !single || Path::new(&candidate.path) != path {
        return Err(format!(
            "{} is not an entry of this repository's gate cache at {}; review a new GC plan",
            candidate.path,
            location.root.display()
        ));
    }
    if !is_real_directory(&path) {
        return Ok(GateCacheReclaim::Gone);
    }
    let retired = retired_rotation(&candidate.entry);
    let expected_key = retired.map_or(candidate.entry.as_str(), |(key, _)| key);
    if expected_key != candidate.cache_key {
        return Err(format!(
            "{}: its cache key changed; review a new GC plan",
            candidate.path
        ));
    }
    if let Some((_, pid)) = retired
        && crate::broker::pid_alive(pid)
    {
        return Err(format!(
            "{}: process {pid} is rotating or removing it",
            candidate.path
        ));
    }

    // `open` would create a missing registry, handing gc a lease in a
    // registry no gate reads and proving nothing.
    require_registry(registry).map_err(|reason| format!("{}: {reason}", candidate.path))?;
    let mut coordinator =
        crate::HostResourceCoordinator::open(registry).map_err(|error| error.to_string())?;
    let request = crate::HostResourceRequest {
        schema_version: crate::HOST_RESOURCE_REQUEST_SCHEMA_VERSION,
        request_id: format!(
            "gc-gate-cache-{}-{}-{}",
            std::process::id(),
            crate::clock::epoch_ms(),
            candidate.entry
        ),
        repository: location.repository_key.clone(),
        worktree_fingerprint: "gc".into(),
        run_id: format!("gc-{}", std::process::id()),
        ttl_seconds: 300,
        holder_pid: Some(std::process::id()),
        resources: vec![crate::HostResourceRequirement {
            key: "managed_cache".into(),
            resource: crate::HostResourceKind::ExclusiveKey {
                name: crate::gates::managed_cache_lease_name(
                    &location.repository_key,
                    &candidate.cache_key,
                ),
            },
        }],
    };
    let grant = coordinator.acquire(&request).map_err(|error| {
        format!(
            "{}: a gate holds this cache ({error}); it was left in place",
            candidate.path
        )
    })?;
    let release = |coordinator: &mut crate::HostResourceCoordinator| {
        crate::warn_unrecorded(
            "release the gate cache lease gc took",
            coordinator.release(
                &grant.lease.lease_id,
                grant.lease.generation,
                &grant.ownership_token,
            ),
        );
    };
    let evidence = crate::gates::running_gate_evidence(main_root);
    if !evidence.is_empty() {
        release(&mut coordinator);
        return Err(format!(
            "{}: a gate of this repository is running ({}); it was left in place",
            candidate.path,
            evidence.join("; ")
        ));
    }
    // The entry must still be the one the operator reviewed. A gate that ran
    // since the plan -- or since a journal recorded it -- changed its last use
    // or its size, and removing it now would discard a cache that became warm
    // again. Checked under the lease, so no gate can change it after this.
    let current_used = last_used_at_ms(&path);
    let current_usage = crate::disk_headroom::directory_usage_without_following_links(&path).ok();
    let current_bytes = current_usage.map(|usage| usage.bytes);
    let current_inodes = current_usage.map(|usage| usage.inodes);
    if current_used != Some(candidate.last_used_at_ms)
        || current_bytes != Some(candidate.estimated_bytes)
        // A plan written before inode counts existed carries none; it is
        // still checked on bytes and last use.
        || candidate
            .estimated_inodes
            .is_some_and(|planned| current_inodes != Some(planned))
    {
        release(&mut coordinator);
        return Err(format!(
            "{}: changed since the plan (last used {:?} -> {:?}, {} -> {:?} bytes); it was \
             left in place, review a new GC plan",
            candidate.path,
            candidate.last_used_at_ms,
            current_used,
            candidate.estimated_bytes,
            current_bytes
        ));
    }
    let condemned = if retired.is_some() {
        path
    } else {
        let aside = location.root.join(format!(
            ".{}.retired-{}-{}",
            candidate.cache_key,
            crate::clock::epoch_ms(),
            std::process::id()
        ));
        if let Err(error) = std::fs::rename(&path, &aside) {
            release(&mut coordinator);
            return Err(format!("{}: cannot rename aside: {error}", candidate.path));
        }
        aside
    };
    release(&mut coordinator);
    let bytes = candidate.estimated_bytes;
    match remove_condemned_tree(&condemned, None, deadline) {
        Ok(TreeRemoval::Complete) => Ok(GateCacheReclaim::Removed(bytes)),
        Ok(TreeRemoval::Interrupted) => Ok(GateCacheReclaim::Interrupted),
        Err(error) => Err(format!("{}: {error}", condemned.display())),
    }
}
