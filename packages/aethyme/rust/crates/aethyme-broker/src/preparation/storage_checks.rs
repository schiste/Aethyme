//! Checks before managed storage is used.

use super::*;

pub(super) fn refuse_managed_storage_symlink_components(
    path: &Path,
) -> Result<(), PreparationError> {
    let components = path.components().collect::<Vec<_>>();
    let mut candidate = PathBuf::new();
    for (index, component) in components.iter().enumerate() {
        match component {
            Component::Prefix(_) | Component::RootDir => candidate.push(component.as_os_str()),
            Component::Normal(part) => candidate.push(part),
            Component::CurDir => continue,
            Component::ParentDir => {
                return Err(invalid_config(format!(
                    "managed storage path {path:?} contains parent traversal"
                )));
            }
        }
        match fs::symlink_metadata(&candidate) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(PreparationError::ManagedStorageSymlink {
                    path: path.to_path_buf(),
                });
            }
            Ok(metadata) if index + 1 < components.len() && !metadata.is_dir() => {
                return Err(invalid_config(format!(
                    "managed storage path {path:?} has a non-directory component"
                )));
            }
            Ok(_) => {}
            Err(source) if source.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(source) => {
                return Err(PreparationError::Io {
                    path: candidate,
                    source,
                });
            }
        }
    }
    Ok(())
}

pub(super) fn require_managed_storage_execution_ready(
    plan: Option<&ManagedPreparationStoragePlan>,
) -> Result<(), PreparationError> {
    let Some(plan) = plan else {
        return Ok(());
    };
    let mut path_count = 0_usize;
    for step in &plan.steps {
        if step.name.is_empty() {
            return Err(invalid_config(
                "managed storage plan contains an unnamed step",
            ));
        }
        for output in &step.outputs {
            if output.relative_path.is_absolute()
                || !output.absolute_path.starts_with(&plan.worktree_root)
                || output.growth_bytes == 0
            {
                return Err(invalid_config(
                    "managed storage plan contains an invalid output reservation",
                ));
            }
            path_count = path_count.saturating_add(1);
        }
        if let Some(cache) = &step.shared_cache {
            if !cache.path.is_absolute() || cache.growth_bytes == 0 {
                return Err(invalid_config(
                    "managed storage plan contains an invalid shared-cache reservation",
                ));
            }
            path_count = path_count.saturating_add(1);
        }
    }
    Err(PreparationError::ManagedStorageNotReady {
        paths: path_count,
        steps: plan.steps.len(),
    })
}
