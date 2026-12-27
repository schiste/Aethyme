//! Reading a stem from a directory.

use super::*;

/// Read the single configuration file for `stem` from `dir` without parsing.
pub fn read_config_text(dir: &Path, stem: &str) -> Result<Option<ConfigText>, ConfigSourceError> {
    let Some(path) = resolve_config_path(dir, stem)? else {
        return Ok(None);
    };
    let format = ConfigFormat::from_path(&path).unwrap_or(ConfigFormat::Toml);
    match std::fs::read_to_string(&path) {
        Ok(text) => Ok(Some(ConfigText { path, format, text })),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(ConfigSourceError::Read {
            path,
            message: error.to_string(),
        }),
    }
}

/// The single configuration file for `stem` in `dir` as TOML text (see
/// [`ConfigText::toml_text`]), with the path it was read from.
pub fn read_config_toml(
    dir: &Path,
    stem: &str,
) -> Result<Option<(PathBuf, String)>, ConfigSourceError> {
    let Some(text) = read_config_text(dir, stem)? else {
        return Ok(None);
    };
    let toml = text.toml_text()?.into_owned();
    Ok(Some((text.path, toml)))
}

/// Load and parse the single configuration file for `stem` from `dir`
/// (normally `<checkout>/.aethyme`). `Ok(None)` when no twin exists.
pub fn load_config(dir: &Path, stem: &str) -> Result<Option<ConfigDocument>, ConfigSourceError> {
    read_config_text(dir, stem)?
        .map(|text| text.parse())
        .transpose()
}
