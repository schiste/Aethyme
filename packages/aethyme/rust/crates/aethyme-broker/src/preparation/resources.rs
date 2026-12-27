//! The host resources of a preparation.

use super::*;

pub(super) fn preparation_resource_request(
    broker: &Broker,
    session_id: i64,
    root: &Path,
    digest: &str,
    mode: SharedCacheMode,
    max_concurrent: u32,
) -> Result<HostResourceRequest, PreparationError> {
    let repository = repository_identity(broker);
    let worktree_fingerprint = hash_text(&root.to_string_lossy());
    let run_id = format!("prepare-s{session_id}-{}", &digest[..12]);
    // One preparation can ask more than once (alone, then sharing); each
    // attempt is its own request.
    static NEXT_ATTEMPT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let attempt = NEXT_ATTEMPT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    Ok(HostResourceRequest {
        schema_version: crate::HOST_RESOURCE_REQUEST_SCHEMA_VERSION,
        request_id: format!("{run_id}-{}-{}-{attempt}", std::process::id(), now_ms()),
        repository: repository.clone(),
        worktree_fingerprint,
        run_id,
        ttl_seconds: PREPARATION_LEASE_TTL_SECONDS,
        holder_pid: Some(std::process::id()),
        resources: match mode {
            SharedCacheMode::Exclusive => preparation_cache_exclusive_resources(&repository),
            SharedCacheMode::Shared => vec![preparation_cache_users(
                &repository,
                SHARED_CACHE_USER_UNITS / max_concurrent.clamp(1, SHARED_CACHE_MAX_CONCURRENT),
            )],
        },
    })
}

pub(crate) fn preparation_cache_lease_name(repository: &str) -> String {
    format!("aethyme-prepare-cache:{repository}")
}

pub(super) fn preparation_cache_users(repository: &str, units: u32) -> HostResourceRequirement {
    HostResourceRequirement {
        key: "preparation_cache_users".into(),
        resource: HostResourceKind::Capacity {
            pool: format!("aethyme-prepare-cache-users:{repository}"),
            units,
            limit: SHARED_CACHE_USER_UNITS,
            pressure: None,
        },
    }
}

/// What a holder that needs a repository's shared cache alone must be
/// granted: the cache key, which excludes every other such holder, and the
/// whole user pool, which excludes every preparation sharing the cache.
pub(crate) fn preparation_cache_exclusive_resources(
    repository: &str,
) -> Vec<HostResourceRequirement> {
    vec![
        HostResourceRequirement {
            key: "preparation_cache".into(),
            resource: HostResourceKind::ExclusiveKey {
                name: preparation_cache_lease_name(repository),
            },
        },
        preparation_cache_users(repository, SHARED_CACHE_USER_UNITS),
    ]
}
