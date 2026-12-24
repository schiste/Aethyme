//! Validating the configuration.

use super::*;

pub(super) fn validate_config(config: &PreparationConfig) -> Result<(), PreparationError> {
    if config.schema_version != PREPARATION_SCHEMA_VERSION {
        return Err(invalid_config(format!(
            "unsupported schema {}; expected {PREPARATION_SCHEMA_VERSION}",
            config.schema_version
        )));
    }
    if config.steps.is_empty() {
        return Err(invalid_config("steps must not be empty"));
    }
    // A budget on a store that is never shared is a configuration mistake
    // rather than a harmless no-op: it reads as a disk bound that is not being
    // applied, which is the belief the field exists to remove.
    if config.shared_cache.is_some()
        && !config
            .steps
            .iter()
            .any(|step| step.cache == PreparationCachePolicy::RepositoryShared)
    {
        return Err(invalid_config(
            "shared_cache requires at least one step with cache = \"repository_shared\"",
        ));
    }
    if let Some(cache) = &config.shared_cache
        && !(1..=SHARED_CACHE_MAX_CONCURRENT).contains(&cache.max_concurrent)
    {
        return Err(invalid_config(format!(
            "shared_cache.max_concurrent must be 1..={SHARED_CACHE_MAX_CONCURRENT}"
        )));
    }
    // The managed-storage owner is granted the cache key alone and accounts
    // for growth as the only writer; it has no rule for a second writer.
    if config.managed_storage.is_some()
        && config
            .shared_cache
            .as_ref()
            .is_some_and(|cache| cache.max_concurrent > 1)
    {
        return Err(invalid_config(
            "shared_cache.max_concurrent above 1 cannot be combined with managed_storage",
        ));
    }
    let mut runtime_names = BTreeSet::new();
    for runtime in &config.runtimes {
        validate_name_and_command("runtime", &runtime.name, &runtime.command)?;
        if !runtime_names.insert(runtime.name.as_str()) {
            return Err(invalid_config(format!(
                "duplicate runtime {:?}",
                runtime.name
            )));
        }
    }
    let mut names = BTreeSet::new();
    for step in &config.steps {
        validate_name_and_command("step", &step.name, &step.command)?;
        if !names.insert(step.name.as_str()) {
            return Err(invalid_config(format!("duplicate step {:?}", step.name)));
        }
        if !step.shared_package_caches.is_empty()
            && step.cache != PreparationCachePolicy::RepositoryShared
        {
            return Err(invalid_config(format!(
                "step {:?} shared_package_caches requires cache = \"repository_shared\"",
                step.name
            )));
        }
        let mut package_caches = BTreeSet::new();
        for package_cache in &step.shared_package_caches {
            if !package_caches.insert(*package_cache) {
                return Err(invalid_config(format!(
                    "step {:?} declares duplicate shared package cache {:?}",
                    step.name, package_cache
                )));
            }
        }
        if step.outputs.is_empty() {
            return Err(invalid_config(format!(
                "step {:?} must declare at least one output",
                step.name
            )));
        }
        if step.restore != PreparationRestore::None {
            if step.cache != PreparationCachePolicy::RepositoryShared {
                return Err(invalid_config(format!(
                    "step {:?} restore requires cache = \"repository_shared\"",
                    step.name
                )));
            }
            if let Some(output) = step
                .outputs
                .iter()
                .find(|output| !output.ends_with(['/', '\\']))
            {
                return Err(invalid_config(format!(
                    "step {:?} restore needs every output to be a directory with a trailing \"/\"; {output:?} is not",
                    step.name
                )));
            }
        }
        if let Some(command) = &step.offline_command {
            validate_name_and_command("offline step", &step.name, command)?;
        }
        for path in step.inputs.iter().chain(&step.outputs) {
            validate_relative_path(path)?;
        }
    }
    if let Some(profile) = &config.managed_storage {
        validate_managed_storage_profile(config, profile)?;
    }
    Ok(())
}
