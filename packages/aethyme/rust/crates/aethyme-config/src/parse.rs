//! Parsing text in either format.

use super::*;

/// Parse configuration text in `format`. `path` is used for diagnostics only.
pub fn parse_config_text(
    path: impl AsRef<Path>,
    format: ConfigFormat,
    text: &str,
) -> Result<ConfigDocument, ConfigSourceError> {
    let path = path.as_ref().to_path_buf();
    let (value, spans) = match format {
        ConfigFormat::Toml => locate::parse_toml(&path, text)?,
        ConfigFormat::Yaml => yaml::parse_yaml(&path, text)?,
    };
    Ok(ConfigDocument {
        format,
        path,
        value,
        spans,
    })
}

/// Parse configuration text, choosing the format from `path`'s extension
/// (TOML when the extension is not a configuration one).
pub fn parse_config_text_at(
    path: impl AsRef<Path>,
    text: &str,
) -> Result<ConfigDocument, ConfigSourceError> {
    let path = path.as_ref();
    parse_config_text(
        path,
        ConfigFormat::from_path(path).unwrap_or(ConfigFormat::Toml),
        text,
    )
}
