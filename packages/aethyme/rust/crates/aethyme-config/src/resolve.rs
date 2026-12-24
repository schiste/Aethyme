//! Choosing the single file of a stem.

use super::*;

/// The single configuration file for `stem` in `dir`, if any. Two twins
/// present is [`ConfigSourceError::Ambiguous`].
pub fn resolve_config_path(dir: &Path, stem: &str) -> Result<Option<PathBuf>, ConfigSourceError> {
    validate_stem(stem)?;
    let mut present = present_config_paths_checked(dir, stem)?;
    match present.len() {
        0 => Ok(None),
        1 => Ok(present.pop()),
        _ => Err(ConfigSourceError::Ambiguous {
            stem: stem.to_string(),
            paths: present,
        }),
    }
}

/// Like [`resolve_config_path`], but when nothing exists returns the path a
/// new file of the default (TOML) format would take. Useful for messages and
/// for writers that create the file.
pub fn config_path_or_default(dir: &Path, stem: &str) -> Result<PathBuf, ConfigSourceError> {
    Ok(resolve_config_path(dir, stem)?.unwrap_or_else(|| dir.join(format!("{stem}.toml"))))
}
