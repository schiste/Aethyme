//! Where a gate cache is, and what is found there.

use super::*;

/// Where this repository's gate cache lives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GateCacheLocation {
    /// `<host cache>/gates/<repository key>`.
    pub(crate) root: PathBuf,
    pub(crate) repository_key: String,
    /// The host resource registry a running gate records its cache lease in.
    /// `None` when it cannot be located, which holds every entry.
    pub(crate) registry: Option<PathBuf>,
}

/// Resolve the location using the paths captured by an owning Broker handle.
pub(crate) fn location_in(
    main_root: &Path,
    storage: &crate::gates::GateStorageLocations,
) -> Option<GateCacheLocation> {
    let repo = GitRepo::discover(main_root).ok()?;
    let repository_key = crate::gates::repository_key(&repo).0;
    // Where gates write now (the host cache, or a storage root by
    // `[placement]`); a host cache left behind is the storage worker's.
    let cache = storage.gate_cache_dir()?;
    let registry = match storage {
        crate::gates::GateStorageLocations::Defaults => crate::default_host_resource_db_path().ok(),
        crate::gates::GateStorageLocations::Captured {
            host_resource_db_path,
            ..
        } => host_resource_db_path.clone(),
    };
    Some(GateCacheLocation {
        root: cache.join("gates").join(&repository_key),
        repository_key,
        registry,
    })
}

pub(super) fn is_real_directory(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir())
}

pub(super) fn cache_directory_status(
    metadata: std::io::Result<std::fs::Metadata>,
    fail_closed: bool,
) -> Result<bool, ()> {
    match metadata {
        Ok(metadata) => Ok(metadata.is_dir()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(_) if fail_closed => Err(()),
        Err(_) => Ok(false),
    }
}

/// `(cache key, pid)` for `.<key>.retired-<ms>-<pid>`, the name a gate gives
/// an oversized entry between renaming it aside and removing it. The
/// directory survives only when that process died in between -- or, for a
/// `gc apply` in progress, while it is still deleting.
pub(crate) fn retired_rotation(name: &str) -> Option<(&str, i64)> {
    let (key, tail) = name.strip_prefix('.')?.rsplit_once(".retired-")?;
    let (millis, pid) = tail.split_once('-')?;
    if key.is_empty() || millis.parse::<u64>().is_err() {
        return None;
    }
    Some((key, pid.parse().ok()?))
}
