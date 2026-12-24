//! Loading and parsing the configuration.

use super::*;

pub(crate) fn load_config(root: &Path) -> Result<Option<PreparationConfig>, PreparationError> {
    // `.aethyme/prepare.toml`, `.yaml` or `.yml` (#1223), as TOML text.
    match aethyme_config::read_config_toml(&root.join(aethyme_config::CONFIG_DIR), "prepare") {
        Ok(Some((_, text))) => parse_config(&text).map(Some),
        Ok(None) => Ok(None),
        Err(error) => Err(config_source_error(error)),
    }
}

pub(super) fn config_source_error(error: aethyme_config::ConfigSourceError) -> PreparationError {
    PreparationError::InvalidConfig {
        path: error.path().map_or_else(
            || PREPARATION_CONFIG_RELPATH.into(),
            |path| path.display().to_string(),
        ),
        reason: error.to_string(),
    }
}

/// Parse and validate preparation configuration already read from an exact
/// source, a checkout file or a committed blob alike.
pub(crate) fn parse_config(text: &str) -> Result<PreparationConfig, PreparationError> {
    let mut config: PreparationConfig =
        toml::from_str(text).map_err(|error| PreparationError::InvalidConfig {
            path: PREPARATION_CONFIG_RELPATH.into(),
            reason: error.to_string(),
        })?;
    for step in &mut config.steps {
        step.shared_package_caches.sort_unstable();
    }
    if config.shared_cache.is_none()
        && config
            .steps
            .iter()
            .any(|step| step.cache == PreparationCachePolicy::RepositoryShared)
    {
        config.shared_cache = Some(SharedCacheBudget::default());
    }
    // Zero no longer means "unbounded": the repository store holds the shared
    // package store, which must stay reclaimable. It means the default cap.
    if let Some(cache) = config.shared_cache.as_mut()
        && cache.max_bytes == 0
    {
        cache.max_bytes = default_shared_cache_max_bytes();
    }
    validate_config(&config)?;
    Ok(config)
}
