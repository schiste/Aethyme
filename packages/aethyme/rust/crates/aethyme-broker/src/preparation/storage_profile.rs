//! Validating the managed storage profile.

use super::*;

pub(super) fn validate_managed_storage_profile(
    config: &PreparationConfig,
    profile: &ManagedPreparationStorageProfile,
) -> Result<(), PreparationError> {
    let configured_steps = config
        .steps
        .iter()
        .map(|step| step.name.as_str())
        .collect::<BTreeSet<_>>();
    for name in profile.steps.keys() {
        if !configured_steps.contains(name.as_str()) {
            return Err(invalid_config(format!(
                "managed_storage.steps contains unknown preparation step {name:?}"
            )));
        }
    }

    let mut declared_output_roots = Vec::<(PathBuf, String, String)>::new();
    let mut total_growth_bytes = 0_u64;
    for step in &config.steps {
        let storage = profile.steps.get(&step.name).ok_or_else(|| {
            invalid_config(format!(
                "managed_storage.steps is missing preparation step {:?}",
                step.name
            ))
        })?;
        if step.outputs.iter().collect::<BTreeSet<_>>().len() != step.outputs.len() {
            return Err(invalid_config(format!(
                "managed_storage step {:?} cannot bound duplicate declared output paths",
                step.name
            )));
        }
        let declared_outputs = step.outputs.iter().collect::<BTreeSet<_>>();
        let bounded_outputs = storage.output_growth_bytes.keys().collect::<BTreeSet<_>>();
        if declared_outputs != bounded_outputs {
            return Err(invalid_config(format!(
                "managed_storage.steps.{:?}.output_growth_bytes must cover exactly the step's declared outputs",
                step.name
            )));
        }

        for (output, growth_bytes) in &storage.output_growth_bytes {
            if *growth_bytes == 0 {
                return Err(invalid_config(format!(
                    "managed growth for output {output:?} in step {:?} must be positive",
                    step.name
                )));
            }
            let relative_path = normalized_managed_output_path(output)?;
            if let Some((_, other_step, other_output)) = declared_output_roots
                .iter()
                .find(|(existing, _, _)| paths_overlap(existing, &relative_path))
            {
                return Err(invalid_config(format!(
                    "managed output roots {other_output:?} in step {other_step:?} and {output:?} in step {:?} overlap",
                    step.name
                )));
            }
            declared_output_roots.push((relative_path, step.name.clone(), output.clone()));
            total_growth_bytes =
                total_growth_bytes
                    .checked_add(*growth_bytes)
                    .ok_or_else(|| {
                        invalid_config(
                            "managed output growth total exceeds the supported u64 range",
                        )
                    })?;
        }

        match (step.cache, storage.shared_cache_growth_bytes) {
            (PreparationCachePolicy::RepositoryShared, Some(growth_bytes)) if growth_bytes > 0 => {
                total_growth_bytes =
                    total_growth_bytes
                        .checked_add(growth_bytes)
                        .ok_or_else(|| {
                            invalid_config(
                                "managed shared-cache growth total exceeds the supported u64 range",
                            )
                        })?;
            }
            (PreparationCachePolicy::RepositoryShared, Some(_)) => {
                return Err(invalid_config(format!(
                    "managed shared-cache growth for step {:?} must be positive",
                    step.name
                )));
            }
            (PreparationCachePolicy::RepositoryShared, None) => {
                return Err(invalid_config(format!(
                    "managed_storage.steps.{:?}.shared_cache_growth_bytes is required for cache = \"repository_shared\"",
                    step.name
                )));
            }
            (PreparationCachePolicy::WorktreeLocal, Some(_)) => {
                return Err(invalid_config(format!(
                    "managed_storage.steps.{:?}.shared_cache_growth_bytes requires cache = \"repository_shared\"",
                    step.name
                )));
            }
            (PreparationCachePolicy::WorktreeLocal, None) => {}
        }
    }
    if total_growth_bytes == 0 {
        return Err(invalid_config(
            "managed_storage must declare at least one positive output or shared-cache growth bound",
        ));
    }
    Ok(())
}
