//! Why a runtime is stale, and its cache.

use super::*;

/// Why a stale checkout's runtimes no longer match, for its status reason.
pub(super) fn runtime_stale_reason(
    recorded: &[package_store::RuntimeIdentity],
    current: &[package_store::RuntimeIdentity],
    from_probe: bool,
) -> Option<String> {
    let mut changed = Vec::new();
    for previous in recorded {
        if previous.runtime_identity == Some(package_store::RuntimeIdentityState::Unverified) {
            changed.push(format!(
                "{} (unverified: {})",
                previous.name,
                previous
                    .unverified_reason
                    .as_deref()
                    .unwrap_or("probe failed")
            ));
        }
    }
    for runtime in current {
        let Some(previous) = recorded
            .iter()
            .find(|previous| previous.name == runtime.name)
        else {
            changed.push(format!("{} (not probed yet)", runtime.name));
            continue;
        };
        if !previous.verified() {
            continue;
        }
        if from_probe {
            if previous.probe_sha256 != runtime.probe_sha256 {
                changed.push(format!(
                    "{} (probe output now {:?})",
                    runtime.name,
                    runtime.probe_summary.as_deref().unwrap_or("")
                ));
            }
        } else if !previous.same_executable(runtime) {
            changed.push(format!(
                "{} (executable changed since its probe)",
                runtime.name
            ));
        }
    }
    (!changed.is_empty()).then(|| {
        format!(
            "runtime changed: {}; prepare runs the probes again",
            changed.join(", ")
        )
    })
}

pub(super) fn ensure_shared_package_cache_directory(
    cache_root: &Path,
    directory_name: &str,
) -> Result<PathBuf, PreparationError> {
    let invalid = |path: &Path, reason: &str| PreparationError::SharedPackageCachePathInvalid {
        path: path.to_path_buf(),
        reason: reason.to_owned(),
    };
    let root_metadata =
        fs::symlink_metadata(cache_root).map_err(|source| PreparationError::Io {
            path: cache_root.to_path_buf(),
            source,
        })?;
    if root_metadata.file_type().is_symlink() || !root_metadata.is_dir() {
        return Err(invalid(
            cache_root,
            "the bound cache root is not a real directory",
        ));
    }
    let canonical_root = fs::canonicalize(cache_root).map_err(|source| PreparationError::Io {
        path: cache_root.to_path_buf(),
        source,
    })?;
    let path = cache_root.join(directory_name);
    match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            return Err(invalid(&path, "symlinks are refused"));
        }
        Ok(metadata) if !metadata.is_dir() => {
            return Err(invalid(&path, "the existing path is not a directory"));
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => match fs::create_dir(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(source) => {
                return Err(PreparationError::Io {
                    path: path.clone(),
                    source,
                });
            }
        },
        Err(source) => return Err(PreparationError::Io { path, source }),
    }
    let metadata = fs::symlink_metadata(&path).map_err(|source| PreparationError::Io {
        path: path.clone(),
        source,
    })?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(invalid(&path, "the selected path is not a real directory"));
    }
    let canonical_path = fs::canonicalize(&path).map_err(|source| PreparationError::Io {
        path: path.clone(),
        source,
    })?;
    if canonical_path.parent() != Some(canonical_root.as_path())
        || canonical_path.file_name().and_then(|name| name.to_str()) != Some(directory_name)
    {
        return Err(invalid(
            &path,
            "the selected directory resolves outside the bound cache root",
        ));
    }
    Ok(path)
}
