//! Reading one setting value strictly.

use super::*;

pub(super) fn absolute_path(key: &str, value: &toml::Value) -> Result<PathBuf, String> {
    let Some(text) = value.as_str() else {
        return Err(format!("transcripts.{key} must be a path string"));
    };
    let path = PathBuf::from(text);
    if !path.is_absolute() {
        return Err(format!("transcripts.{key} must be an absolute path"));
    }
    Ok(path)
}

pub(super) fn positive_integer(
    key: &str,
    value: &toml::Value,
    minimum: i64,
) -> Result<u64, String> {
    match value.as_integer() {
        Some(number) if number >= minimum => Ok(number as u64),
        _ => Err(format!(
            "transcripts.{key} must be an integer of at least {minimum}"
        )),
    }
}

pub(super) fn days(key: &str, value: &toml::Value) -> Result<u32, String> {
    let days = positive_integer(key, value, 1)?;
    if days > MAX_ARCHIVE_AFTER_DAYS as u64 {
        return Err(format!(
            "transcripts.{key} must be at most {MAX_ARCHIVE_AFTER_DAYS}"
        ));
    }
    Ok(days as u32)
}
