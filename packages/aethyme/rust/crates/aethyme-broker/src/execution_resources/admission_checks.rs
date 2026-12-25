//! The host floor and the capacity request.

use super::*;

pub(super) fn host_floor(
    policy: &ResourcePolicy,
    store: &CollaborationStore,
    envelope: Envelope,
) -> Result<(), ResourceError> {
    let required = policy
        .host_floor_bytes
        .checked_add(u64::from(policy.disk_mib) * MIB)
        .ok_or(ResourceError::Stale)?;
    if envelope.disk > u64::from(policy.disk_mib) * MIB {
        return Err(ResourceError::Deferred(
            "declared disk pool is smaller than execution envelope".into(),
        ));
    }
    for path in [
        &policy.temporary_root,
        std::env::temp_dir().as_path(),
        store.project_dir(),
    ] {
        let available = crate::disk_headroom::available_bytes(path).ok_or_else(|| {
            ResourceError::Deferred("host disk capacity cannot be witnessed".into())
        })?;
        if available < required {
            return Err(ResourceError::Deferred("host disk floor".into()));
        }
    }
    Ok(())
}

pub(super) fn request(
    policy: &ResourcePolicy,
    store: &CollaborationStore,
    run: &str,
    envelope: Envelope,
) -> Result<HostResourceRequest, ResourceError> {
    let pool = format!(
        "local-exec:{}",
        ObjectDigest::of(policy.daemon.as_bytes()).hex()
    );
    let capacity = |key: &str, units: u32, limit: u32| HostResourceRequirement {
        key: key.into(),
        resource: HostResourceKind::Capacity {
            pool: format!("{pool}:{key}"),
            units,
            limit,
            pressure: None,
        },
    };
    Ok(HostResourceRequest {
        schema_version: HOST_RESOURCE_REQUEST_SCHEMA_VERSION,
        request_id: format!("local-exec:{run}"),
        repository: store.project().as_str().into(),
        worktree_fingerprint: ObjectDigest::of(store.project_dir().as_os_str().as_encoded_bytes())
            .hex(),
        run_id: run.into(),
        ttl_seconds: 3600,
        holder_pid: None,
        resources: vec![
            HostResourceRequirement {
                key: "native_memory".into(),
                resource: HostResourceKind::Capacity {
                    pool: "aethyme-local-native-memory".into(),
                    units: u32::try_from(envelope.memory.div_ceil(MIB))
                        .map_err(|_| ResourceError::Stale)?,
                    limit: policy.memory_mib,
                    pressure: None,
                },
            },
            HostResourceRequirement {
                key: "native_disk".into(),
                resource: HostResourceKind::Capacity {
                    pool: "aethyme-local-native-disk".into(),
                    units: u32::try_from(envelope.disk.div_ceil(MIB))
                        .map_err(|_| ResourceError::Stale)?,
                    limit: policy.disk_mib,
                    pressure: None,
                },
            },
            capacity(
                "memory",
                u32::try_from(envelope.memory.div_ceil(MIB)).map_err(|_| ResourceError::Stale)?,
                policy.memory_mib,
            ),
            capacity(
                "disk",
                u32::try_from(envelope.disk.div_ceil(MIB)).map_err(|_| ResourceError::Stale)?,
                policy.disk_mib,
            ),
            capacity("pids", envelope.pids, policy.process_slots),
            capacity("jobs", envelope.jobs, policy.job_slots),
        ],
    })
}
