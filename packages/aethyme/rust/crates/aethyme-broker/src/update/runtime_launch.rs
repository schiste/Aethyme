//! Pinning the runtime pair a process launches.

use super::*;

impl ManagedRuntimeLaunch {
    pub fn paths(&self) -> &RuntimeBundlePaths {
        &self.paths
    }

    pub fn pin(&self) -> &RuntimeBundlePin {
        &self.pin
    }
}

/// Resolve a full-identity router/engine pair under the installation's shared
/// updater lock, then pin that exact bundle before releasing the lock. `None`
/// means the executable is not installer-managed and may use its usual
/// unmanaged sibling lookup.
pub fn pin_runtime_pair_for_build(
    executable: &Path,
    expected_identity: &str,
) -> Result<Option<ManagedRuntimeLaunch>, String> {
    validate_runtime_identity(expected_identity)?;
    let resolved = fs::canonicalize(executable).unwrap_or_else(|_| executable.to_path_buf());
    let Some(receipt) = find_managed_install_receipt(executable, &resolved)? else {
        return Ok(None);
    };
    receipt.validate().map_err(|error| error.to_string())?;
    let _update_lock = acquire_shared_runtime_update_lock(&receipt.managed_root)?;
    validate_managed_versions_directory(&receipt.versions_dir)?;
    let expected_version = expected_identity
        .split_whitespace()
        .next()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "router build identity has no version".to_string())?;
    Version::parse(expected_version)
        .map_err(|error| format!("invalid router build version {expected_version:?}: {error}"))?;
    let expected_prefix = format!("v{expected_version}-");
    let mut budget =
        RuntimeValidationBudget::new(MAX_RUNTIME_PAIR_VALIDATION, MAX_RUNTIME_PAIR_HASH_BYTES);
    let mut entries = 0usize;
    let mut candidates = Vec::new();
    for entry in fs::read_dir(&receipt.versions_dir)
        .map_err(|error| format!("read managed versions directory: {error}"))?
    {
        entries += 1;
        if entries > MAX_RUNTIME_VERSION_ENTRIES {
            return Err("managed versions directory exceeds the candidate inventory limit".into());
        }
        let entry = entry.map_err(|error| format!("read managed runtime candidate: {error}"))?;
        let name = entry.file_name();
        let name_text = name
            .to_str()
            .ok_or_else(|| "managed runtime candidate name is not UTF-8".to_string())?;
        if !name_text.starts_with(&expected_prefix) {
            continue;
        }
        let file_type = entry
            .file_type()
            .map_err(|error| format!("inspect managed runtime candidate: {error}"))?;
        if !file_type.is_dir() || file_type.is_symlink() {
            return Err(format!(
                "managed runtime candidate {name_text:?} is not a real version directory"
            ));
        }
        candidates.push(name_text.to_string());
        if candidates.len() > MAX_RUNTIME_VERSION_CANDIDATES {
            return Err("managed runtime candidates exceed the bounded identity scan limit".into());
        }
    }

    let mut matched: Option<RuntimeBundlePaths> = None;
    for candidate in candidates {
        if let Some(pair) = validate_runtime_bundle_pair(
            &receipt.managed_root,
            &candidate,
            expected_identity,
            &mut budget,
        )? {
            if matched.is_some() {
                return Err(
                    "multiple immutable runtime pairs match this router build identity; refusing ambiguous engine selection"
                        .into(),
                );
            }
            matched = Some(pair);
        }
    }
    let pair = matched.ok_or_else(|| {
        "no validated installer-managed router/engine pair matches this build identity; retry after updates finish, or run `aethyme update apply` to restore a paired release and rerun the command".to_string()
    })?;
    let pin = RuntimeBundlePin::acquire_shared(pair.managed_root(), pair.bundle_name())
        .map_err(|error| format!("pin selected managed runtime pair: {error}"))?;
    Ok(Some(ManagedRuntimeLaunch { paths: pair, pin }))
}

fn validate_managed_versions_directory(path: &Path) -> Result<(), String> {
    let metadata = fs::symlink_metadata(path).map_err(|error| {
        format!(
            "inspect managed versions directory {}: {error}",
            path.display()
        )
    })?;
    // SAFETY: `geteuid` has no preconditions and only reads this process's effective UID.
    let uid = unsafe { libc::geteuid() };
    if !metadata.is_dir()
        || metadata.uid() != uid
        || metadata.mode() & 0o022 != 0
        || fs::canonicalize(path).ok().as_deref() != Some(path)
    {
        return Err(format!(
            "managed versions directory is not a private real directory: {}",
            path.display()
        ));
    }
    Ok(())
}
