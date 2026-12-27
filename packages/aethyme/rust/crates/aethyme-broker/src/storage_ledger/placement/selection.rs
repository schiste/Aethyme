//! Choosing the root for new data.

use super::*;

/// The storage root `placement` names, or the one adopted root.
pub fn select_storage_root(host_state: &Path, placement: &Placement) -> Result<PathBuf, Fallback> {
    match &placement.storage_root {
        Some(path) if !path.is_absolute() => Err(Fallback::ConfigInvalid),
        Some(path) => Ok(path.clone()),
        None => {
            let adopted = super::super::check::adopted_storage_roots(host_state);
            match adopted.as_slice() {
                [] => Err(Fallback::NoStorageRoot),
                [one] => Ok(one.clone()),
                _ => Err(Fallback::AmbiguousStorageRoot),
            }
        }
    }
}

/// Where `data` goes now, from `storage.toml` and the root's state. A
/// fallback is counted once per call (`storage_placement_fallback_<reason>`).
pub fn resolve(host_state: &Path, data: Data) -> Resolved {
    let (placement, error) = Placement::load(host_state);
    let resolved = if error.is_some() {
        // Nothing configured can be trusted, and the default is the host.
        Resolved::host(Location::Host, Some(Fallback::ConfigInvalid))
    } else {
        resolve_with(host_state, &placement, data)
    };
    if let Some(fallback) = resolved.fallback {
        crate::phase_telemetry::add(fallback.counter(), Duration::ZERO);
    }
    resolved
}

/// [`resolve`] for an already loaded `placement`, counting nothing.
pub fn resolve_with(host_state: &Path, placement: &Placement, data: Data) -> Resolved {
    let configured = placement.configured(data);
    if configured == Location::Host {
        return Resolved::host(configured, None);
    }
    let root = match select_storage_root(host_state, placement) {
        Ok(root) => root,
        Err(fallback) => return Resolved::host(configured, Some(fallback)),
    };
    match qualify(&root) {
        Ok(()) => Resolved {
            configured,
            storage_root: Some(root),
            fallback: None,
        },
        Err(fallback) => Resolved::host(configured, Some(fallback)),
    }
}
