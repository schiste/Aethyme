//! Planning managed storage.

use super::*;

pub(super) fn normalized_managed_output_path(path: &str) -> Result<PathBuf, PreparationError> {
    validate_relative_path(path)?;
    let mut normalized = PathBuf::new();
    for component in Path::new(path).components() {
        match component {
            Component::Normal(segment) => normalized.push(segment),
            _ => {
                return Err(invalid_config(format!(
                    "managed output path {path:?} must contain only normal relative components"
                )));
            }
        }
    }
    if normalized.as_os_str().is_empty() {
        return Err(invalid_config(format!(
            "managed output path {path:?} must name a path below the worktree root"
        )));
    }
    Ok(normalized)
}

pub(super) fn paths_overlap(left: &Path, right: &Path) -> bool {
    left.starts_with(right) || right.starts_with(left)
}

pub(super) fn managed_preparation_storage_plan(
    worktree_root: &Path,
    config: &PreparationConfig,
    shared_cache_path: Option<&Path>,
) -> Result<Option<ManagedPreparationStoragePlan>, PreparationError> {
    let Some(profile) = &config.managed_storage else {
        return Ok(None);
    };
    validate_config(config)?;

    if !worktree_root.is_absolute() {
        return Err(invalid_config(
            "the broker-captured preparation worktree root must be absolute",
        ));
    }
    refuse_managed_storage_symlink_components(worktree_root)?;
    let root_metadata =
        fs::symlink_metadata(worktree_root).map_err(|source| PreparationError::Io {
            path: worktree_root.to_path_buf(),
            source,
        })?;
    if !root_metadata.is_dir() {
        return Err(invalid_config(
            "the broker-captured preparation worktree root is not a directory",
        ));
    }

    let needs_shared_cache = config.steps.iter().any(|step| {
        profile
            .steps
            .get(&step.name)
            .is_some_and(|storage| storage.shared_cache_growth_bytes.is_some())
    });
    match (needs_shared_cache, shared_cache_path) {
        (true, None) => {
            return Err(invalid_config(
                "managed shared-cache growth has no digest-specific cache path from captured broker storage context",
            ));
        }
        (false, Some(_)) => {
            return Err(invalid_config(
                "a managed shared-cache path was supplied without a shared-cache growth declaration",
            ));
        }
        _ => {}
    }
    if let Some(path) = shared_cache_path {
        if !path.is_absolute() {
            return Err(invalid_config(
                "the broker-captured managed shared-cache path must be absolute",
            ));
        }
        refuse_managed_storage_symlink_components(path)?;
    }

    let mut steps = Vec::with_capacity(config.steps.len());
    for step in &config.steps {
        let storage = profile.steps.get(&step.name).ok_or_else(|| {
            invalid_config(format!(
                "managed_storage.steps is missing preparation step {:?}",
                step.name
            ))
        })?;
        let mut outputs = Vec::with_capacity(step.outputs.len());
        for output in &step.outputs {
            let relative_path = normalized_managed_output_path(output)?;
            let absolute_path = worktree_root.join(&relative_path);
            refuse_managed_storage_symlink_components(&absolute_path)?;
            if let Some(cache_path) = shared_cache_path
                && paths_overlap(&absolute_path, cache_path)
            {
                return Err(invalid_config(format!(
                    "managed output {output:?} overlaps the digest-specific shared-cache path"
                )));
            }
            let growth_bytes = *storage.output_growth_bytes.get(output).ok_or_else(|| {
                invalid_config(format!(
                    "managed output {output:?} in step {:?} has no growth declaration",
                    step.name
                ))
            })?;
            outputs.push(ManagedPreparationOutputPlan {
                relative_path,
                absolute_path,
                growth_bytes,
            });
        }
        let shared_cache = if let Some(growth_bytes) = storage.shared_cache_growth_bytes {
            let path = shared_cache_path.ok_or_else(|| {
                invalid_config(
                    "managed shared-cache growth has no digest-specific cache path from captured broker storage context",
                )
            })?;
            Some(ManagedPreparationCachePlan {
                path: path.to_path_buf(),
                growth_bytes,
            })
        } else {
            None
        };
        steps.push(ManagedPreparationStepStoragePlan {
            name: step.name.clone(),
            outputs,
            shared_cache,
        });
    }

    Ok(Some(ManagedPreparationStoragePlan {
        worktree_root: worktree_root.to_path_buf(),
        steps,
    }))
}
