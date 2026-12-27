//! Reading a stem through a caller-supplied reader.

use super::*;

/// Read the configuration text for `stem` through `read`, which receives each
/// candidate path (`<dir_label>/<stem>.<ext>`, for example
/// `.aethyme/config.yaml`) and returns its content when present. This is the
/// entry point for reads that are not plain filesystem reads, such as a file
/// at a Git commit.
pub fn read_config_text_with<E, F>(
    dir_label: &str,
    stem: &str,
    read: F,
) -> Result<Option<ConfigText>, E>
where
    E: From<ConfigSourceError>,
    F: FnMut(&str) -> Result<Option<String>, E>,
{
    try_read_config_text_with(dir_label, stem, read)?.map_err(E::from)
}

/// [`read_config_text_with`] for readers whose error type does not convert
/// from [`ConfigSourceError`]: the outer result is the reader's, the inner
/// one the resolution's.
pub fn try_read_config_text_with<E, F>(
    dir_label: &str,
    stem: &str,
    mut read: F,
) -> Result<Result<Option<ConfigText>, ConfigSourceError>, E>
where
    F: FnMut(&str) -> Result<Option<String>, E>,
{
    if let Err(error) = validate_stem(stem) {
        return Ok(Err(error));
    }
    let mut found = Vec::new();
    for name in candidate_file_names(stem) {
        let relpath = if dir_label.is_empty() {
            name
        } else {
            format!("{}/{name}", dir_label.trim_end_matches('/'))
        };
        if let Some(text) = read(&relpath)? {
            found.push((relpath, text));
        }
    }
    if found.len() > 1 {
        return Ok(Err(ConfigSourceError::Ambiguous {
            stem: stem.to_string(),
            paths: found
                .into_iter()
                .map(|(path, _)| PathBuf::from(path))
                .collect(),
        }));
    }
    Ok(Ok(found.pop().map(|(relpath, text)| {
        let path = PathBuf::from(relpath);
        let format = ConfigFormat::from_path(&path).unwrap_or(ConfigFormat::Toml);
        ConfigText { path, format, text }
    })))
}

/// [`read_config_text_with`] followed by parsing.
pub fn load_config_with<E, F>(
    dir_label: &str,
    stem: &str,
    read: F,
) -> Result<Option<ConfigDocument>, E>
where
    E: From<ConfigSourceError>,
    F: FnMut(&str) -> Result<Option<String>, E>,
{
    match read_config_text_with(dir_label, stem, read)? {
        Some(text) => Ok(Some(text.parse()?)),
        None => Ok(None),
    }
}
