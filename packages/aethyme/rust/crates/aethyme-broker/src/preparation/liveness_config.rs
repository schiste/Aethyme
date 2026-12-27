//! Loading the configuration for cache liveness.

use super::*;

pub(super) fn load_config_for_cache_liveness(
    root: &Path,
    deadline: Instant,
) -> Result<Option<PreparationConfig>, PreparationError> {
    check_liveness_deadline(Some(deadline))?;
    let root_metadata = match fs::symlink_metadata(root) {
        Ok(metadata) => metadata,
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => {
            check_liveness_deadline(Some(deadline))?;
            return Ok(None);
        }
        Err(source) => {
            return Err(PreparationError::Io {
                path: root.to_path_buf(),
                source,
            });
        }
    };
    if root_metadata.file_type().is_symlink() || !root_metadata.is_dir() {
        return Err(PreparationError::LivenessIncomplete {
            reason: "checkout root is not a real directory".into(),
        });
    }
    check_liveness_deadline(Some(deadline))?;
    let config_dir = root.join(".aethyme");
    let config_dir_metadata = match fs::symlink_metadata(&config_dir) {
        Ok(metadata) => metadata,
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => {
            check_liveness_deadline(Some(deadline))?;
            return Ok(None);
        }
        Err(source) => {
            return Err(PreparationError::Io {
                path: config_dir,
                source,
            });
        }
    };
    if config_dir_metadata.file_type().is_symlink() || !config_dir_metadata.is_dir() {
        return Err(PreparationError::LivenessIncomplete {
            reason: ".aethyme is not a real directory".into(),
        });
    }
    check_liveness_deadline(Some(deadline))?;
    let path = match aethyme_config::resolve_config_path(
        &root.join(aethyme_config::CONFIG_DIR),
        "prepare",
    ) {
        Ok(Some(path)) => path,
        Ok(None) => root.join(PREPARATION_CONFIG_RELPATH),
        Err(error) => return Err(config_source_error(error)),
    };
    let Some(bytes) = read_bounded_regular_file_for_liveness(
        &path,
        PREPARATION_CACHE_CONFIG_MAX_BYTES,
        deadline,
    )?
    else {
        return Ok(None);
    };
    let text = String::from_utf8(bytes).map_err(|error| invalid_config(error.to_string()))?;
    let format = aethyme_config::ConfigFormat::from_path(&path)
        .unwrap_or(aethyme_config::ConfigFormat::Toml);
    let text = aethyme_config::ConfigText { path, format, text };
    let config = parse_config(&text.toml_text().map_err(config_source_error)?)?;
    check_liveness_deadline(Some(deadline))?;
    Ok(Some(config))
}
