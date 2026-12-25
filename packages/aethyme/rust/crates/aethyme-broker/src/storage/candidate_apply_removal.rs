//! Applying one preparation candidate under its lease.

use super::*;

pub(super) fn apply_preparation_candidate_with_binding(
    candidate: &StoragePreparationCandidate,
    live_roots: &[PathBuf],
    resource_db_path: &Path,
    binding: &crate::broker::PreparationCacheRootBinding,
) -> Result<u64, String> {
    binding
        .validate()
        .map_err(|error| format!("captured preparation-cache root changed: {error}"))?;
    apply_preparation_candidate_with_optional_binding(
        candidate,
        live_roots,
        resource_db_path,
        &binding.path,
        binding.identity.as_deref(),
        Some(binding),
    )
}

pub(super) fn apply_preparation_candidate_with_optional_binding(
    candidate: &StoragePreparationCandidate,
    live_roots: &[PathBuf],
    resource_db_path: &Path,
    cache_root: &Path,
    expected_root_identity: Option<&[u8]>,
    root_binding: Option<&crate::broker::PreparationCacheRootBinding>,
) -> Result<u64, String> {
    apply_preparation_candidate_with_optional_binding_and_observer(
        candidate,
        live_roots,
        resource_db_path,
        cache_root,
        expected_root_identity,
        root_binding,
        &mut || Ok(()),
    )
}

pub(super) fn apply_preparation_candidate_with_optional_binding_and_observer(
    candidate: &StoragePreparationCandidate,
    live_roots: &[PathBuf],
    resource_db_path: &Path,
    cache_root: &Path,
    expected_root_identity: Option<&[u8]>,
    root_binding: Option<&crate::broker::PreparationCacheRootBinding>,
    observer: &mut impl FnMut() -> std::io::Result<()>,
) -> Result<u64, String> {
    let deadline = std::time::Instant::now() + PREPARATION_APPLY_DEADLINE;
    let (lease_repository, retired) = validate_preparation_candidate_shape(candidate, cache_root)?;
    if !crate::preparation::preparation_cache_root_identity_matches(
        cache_root,
        expected_root_identity,
    ) {
        return Err("captured preparation-cache root changed; review a fresh storage plan".into());
    }
    let mut coordinator = None;
    let grant = acquire_preparation_cache_lease(
        &mut coordinator,
        resource_db_path,
        cache_root,
        lease_repository,
        deadline,
    )
    .map_err(|error| match error {
        PreparationCacheLeaseError::Busy => {
            "preparation cache is currently in use; no entry was removed".into()
        }
        PreparationCacheLeaseError::Deadline => {
            "preparation-cache lease deadline elapsed; no entry was removed".into()
        }
        PreparationCacheLeaseError::Unavailable(reason) => {
            format!("cannot safely acquire preparation-cache lease: {reason}")
        }
    })?;
    if let Some(binding) = root_binding {
        binding
            .validate()
            .map_err(|error| format!("captured preparation-cache root changed: {error}"))?;
    }
    let result = apply_preparation_candidate_under_lease(
        candidate,
        live_roots,
        cache_root,
        expected_root_identity,
        deadline,
        retired,
        root_binding,
        observer,
    );
    release_preparation_cache_lease(&mut coordinator, &grant);
    result
}

// The removal sequence keeps its validated roots, deadline, lease kind, and
// observer explicit so each safety check remains visible at the call site.
#[allow(clippy::too_many_arguments)]
fn apply_preparation_candidate_under_lease(
    candidate: &StoragePreparationCandidate,
    live_roots: &[PathBuf],
    cache_root: &Path,
    expected_root_identity: Option<&[u8]>,
    deadline: std::time::Instant,
    retired: bool,
    root_binding: Option<&crate::broker::PreparationCacheRootBinding>,
    observer: &mut impl FnMut() -> std::io::Result<()>,
) -> Result<u64, String> {
    if let Some(binding) = root_binding {
        binding
            .validate()
            .map_err(|error| format!("captured preparation-cache root changed: {error}"))?;
    }
    if !crate::preparation::preparation_cache_root_identity_matches(
        cache_root,
        expected_root_identity,
    ) {
        return Err("captured preparation-cache root changed; review a fresh storage plan".into());
    }
    let repository_path = cache_root.join(&candidate.repository);
    if retired {
        if candidate.path != repository_path
            || candidate.path.parent() != Some(cache_root)
            || !is_real_directory(cache_root)
            || !retired_preparation_store_layout(&candidate.path, Some(deadline))
        {
            return Err("retired preparation cache no longer has a managed layout".into());
        }
    } else {
        for root in live_roots {
            let metadata = std::fs::symlink_metadata(root).map_err(|error| {
                format!(
                    "cannot verify preparation liveness at {}: {error}",
                    root.display()
                )
            })?;
            if metadata.file_type().is_file() {
                // A regular file cannot be a checkout. Recheck its type at
                // apply time so a replacement symlink or special file refuses.
                continue;
            }
            if metadata.file_type().is_symlink() || !metadata.is_dir() {
                return Err(format!(
                    "cannot verify preparation liveness at {}; it is not a real directory",
                    root.display()
                ));
            }
            let key = crate::preparation::current_cache_key_before(root, Some(deadline))
                .map_err(|error| format!("cannot verify preparation liveness: {error}"))?;
            if key.as_deref() == Some(candidate.key.as_str()) {
                return Err("a checkout now computes this key again; it is no longer dead".into());
            }
        }
        if candidate.path.parent() != Some(repository_path.as_path())
            || candidate.path.file_name().and_then(|name| name.to_str())
                != Some(candidate.key.as_str())
            || !is_real_directory(cache_root)
            || !is_real_directory(&repository_path)
            || !is_real_directory(&candidate.path)
        {
            return Err("cache entry is no longer a directory".into());
        }
    }
    let usage = crate::disk_headroom::directory_usage_bounded(&candidate.path, deadline)
        .ok_or_else(|| "cache entry size could not be verified before the deadline".to_string())?;
    if check_preparation_sweep_deadline(deadline).is_err()
        || !is_real_directory(cache_root)
        || !crate::preparation::preparation_cache_root_identity_matches(
            cache_root,
            expected_root_identity,
        )
        || !is_real_directory(&candidate.path)
        || (!retired && !is_real_directory(&repository_path))
        || (retired && !retired_preparation_store_layout(&candidate.path, Some(deadline)))
    {
        return Err("cache entry changed before removal; review a fresh storage plan".into());
    }
    if let Some(binding) = root_binding {
        binding.validate().map_err(|error| {
            format!("captured preparation-cache root changed before removal: {error}")
        })?;
    }
    match remove_preparation_cache_tree_with_binding_and_observer(
        &candidate.path,
        Some(deadline),
        root_binding,
        observer,
    )
    .map(|(outcome, _entries_reclaimed)| outcome)
    .map_err(|error| format!("cannot remove cache entry: {}", error.source))?
    {
        TreeRemoval::Complete => Ok(usage.bytes),
        TreeRemoval::Interrupted => {
            Err("cache removal deadline elapsed; review a fresh storage plan".into())
        }
    }
}
