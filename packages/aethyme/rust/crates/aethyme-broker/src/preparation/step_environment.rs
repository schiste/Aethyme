//! The environment of a preparation step.

use super::*;

#[cfg(test)]
pub(super) fn preparation_step_environment(
    cache_dir: Option<&Path>,
    step: &PreparationStep,
) -> Result<Vec<(String, String)>, PreparationError> {
    preparation_step_environment_with_store(cache_dir, None, step)
}

/// The step's `AETHYME_PREPARE_*` variables. Manager stores live under
/// `store_root` when one is given (the repository-wide store) and under the
/// digest directory `cache_dir` otherwise (`per_input` isolation).
pub(super) fn preparation_step_environment_with_store(
    cache_dir: Option<&Path>,
    store_root: Option<&Path>,
    step: &PreparationStep,
) -> Result<Vec<(String, String)>, PreparationError> {
    let Some(cache_dir) = cache_dir else {
        return Ok(Vec::new());
    };
    let package_root = store_root.unwrap_or(cache_dir);
    let mut environment = vec![(
        "AETHYME_PREPARE_CACHE_DIR".into(),
        cache_dir.to_string_lossy().into_owned(),
    )];
    for package_cache in &step.shared_package_caches {
        // A digest directory from before the shared store holds a real
        // directory under this name: keep using it, so the variable and the
        // `$AETHYME_PREPARE_CACHE_DIR/<name>` spelling name the same store.
        let legacy = fs::symlink_metadata(cache_dir.join(package_cache.directory_name()))
            .is_ok_and(|metadata| metadata.is_dir() && !metadata.file_type().is_symlink());
        let root = if legacy { cache_dir } else { package_root };
        let path = ensure_shared_package_cache_directory(root, package_cache.directory_name())?;
        environment.push((
            package_cache.environment_variable().into(),
            path.to_string_lossy().into_owned(),
        ));
    }
    Ok(environment)
}
