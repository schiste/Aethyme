//! Which gate caches are leased.

use super::*;

/// `Err` naming the path unless the lease registry exists as a file.
pub(super) fn require_registry(registry: &Path) -> Result<(), String> {
    match std::fs::metadata(registry) {
        Ok(metadata) if metadata.is_file() => Ok(()),
        Ok(_) => Err(format!(
            "lease registry at {} is not a file",
            registry.display()
        )),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Err(format!(
            "lease registry not found at {}; a gate cache entry exists, so a gate took a \
             lease in some registry this process cannot see",
            registry.display()
        )),
        Err(error) => Err(format!(
            "lease registry at {} cannot be read: {error}",
            registry.display()
        )),
    }
}

/// Leases in the host registry naming one of this repository's gate caches,
/// keyed by cache key. `Err` when the registry cannot be read, which holds
/// every entry: a registry nobody can read is not evidence that no gate runs.
///
/// An *absent* registry is an error too. Every gate cache entry was created
/// by a gate that first took a lease in it, so an entry without a registry
/// means this process is looking at a different registry than the gates use
/// (another `AETHYME_HOST_STATE_DIR`, say) -- not that no gate holds anything.
/// Read-only opening would otherwise answer with an empty in-memory registry.
pub(super) fn cache_leases(
    location: &GateCacheLocation,
) -> Result<std::collections::BTreeMap<String, Vec<String>>, String> {
    let prefix = crate::gates::managed_cache_lease_name(&location.repository_key, "");
    let registry = location
        .registry
        .as_deref()
        .ok_or_else(|| "the host state directory cannot be resolved".to_string())?;
    require_registry(registry)?;
    let coordinator = crate::HostResourceCoordinator::open_read_only(registry)
        .map_err(|error| error.to_string())?;
    let leases = coordinator.list(false).map_err(|error| error.to_string())?;
    let mut held = std::collections::BTreeMap::<String, Vec<String>>::new();
    for lease in leases {
        for allocation in &lease.allocations {
            if allocation.kind != "exclusive_key" {
                continue;
            }
            let Some(cache_key) = allocation.value.strip_prefix(&prefix) else {
                continue;
            };
            held.entry(cache_key.to_string()).or_default().push(format!(
                "gate cache lease {} is {} (holder pid {})",
                lease.lease_id,
                lease.state.as_str(),
                lease
                    .holder_pid
                    .map_or_else(|| "unknown".to_string(), |pid| pid.to_string()),
            ));
        }
    }
    Ok(held)
}

pub(super) fn cache_leases_until(
    location: &GateCacheLocation,
    mut expired: impl FnMut() -> bool,
) -> Result<Option<std::collections::BTreeMap<String, Vec<String>>>, String> {
    let prefix = crate::gates::managed_cache_lease_name(&location.repository_key, "");
    let registry = location
        .registry
        .as_deref()
        .ok_or_else(|| "the host state directory cannot be resolved".to_string())?;
    require_registry(registry)?;
    let coordinator = crate::HostResourceCoordinator::open_read_only(registry)
        .map_err(|error| error.to_string())?;
    let Some(leases) = coordinator
        .list_until(false, HEALTH_GATE_CACHE_ENTRY_BUDGET, &mut expired)
        .map_err(|error| error.to_string())?
    else {
        return Ok(None);
    };
    let mut held = std::collections::BTreeMap::<String, Vec<String>>::new();
    for lease in leases {
        if expired() {
            return Ok(None);
        }
        for allocation in &lease.allocations {
            if expired() {
                return Ok(None);
            }
            if allocation.kind != "exclusive_key" {
                continue;
            }
            let Some(cache_key) = allocation.value.strip_prefix(&prefix) else {
                continue;
            };
            held.entry(cache_key.to_string()).or_default().push(format!(
                "gate cache lease {} is {} (holder pid {})",
                lease.lease_id,
                lease.state.as_str(),
                lease
                    .holder_pid
                    .map_or_else(|| "unknown".to_string(), |pid| pid.to_string()),
            ));
        }
    }
    Ok((!expired()).then_some(held))
}
