//! The baseline's own configuration.

use super::*;

pub(super) fn baseline_config_toml<F>(
    stem: &str,
    read: F,
) -> Result<Option<String>, ResolutionError>
where
    F: FnMut(&str) -> Result<Option<String>, ResolutionError>,
{
    let config = aethyme_config::try_read_config_text_with(aethyme_config::CONFIG_DIR, stem, read)?;
    let Some(text) = config.map_err(|error| {
        invalid(format!(
            "baseline {}/{stem} configuration is unresolved: {error}",
            aethyme_config::CONFIG_DIR
        ))
    })?
    else {
        return Ok(None);
    };
    let toml = text.toml_text().map_err(|error| {
        invalid(format!(
            "baseline {} configuration is invalid: {error}",
            text.path.display()
        ))
    })?;
    Ok(Some(toml.into_owned()))
}

pub(super) fn validate_baseline_config_kind(
    path: &str,
    kind: EntryKind,
) -> Result<(), ResolutionError> {
    match kind {
        EntryKind::Regular | EntryKind::Executable => Ok(()),
        EntryKind::Symlink => Err(invalid(format!(
            "baseline configuration {path} is a symlink"
        ))),
    }
}

pub(super) fn decode_baseline_config(
    path: &str,
    bytes: Vec<u8>,
) -> Result<String, ResolutionError> {
    String::from_utf8(bytes).map_err(|error| {
        invalid(format!(
            "baseline configuration {path} is not UTF-8: {error}"
        ))
    })
}

pub(super) fn parse_baseline_gates(
    config: &str,
) -> Result<Vec<crate::gates::Gate>, ResolutionError> {
    crate::gates::parse_gates(config)
        .map_err(|error| invalid(format!("baseline .aethyme/gates is invalid: {error}")))
}
