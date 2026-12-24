//! Writing changed settings back to the file.

use super::*;

/// Apply `change` to the settings file, keeping every other line, and return
/// the resulting settings. The file is replaced atomically.
pub(crate) fn write_settings(
    host_dir: &Path,
    change: &SettingsChange,
) -> Result<TranscriptsConfig, String> {
    let path = host_dir.join(SETTINGS_FILE);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(format!("cannot read the transcript settings: {error}")),
    };
    let mut document: toml_edit::DocumentMut = text
        .parse()
        .map_err(|error| format!("the transcript settings are not valid TOML: {error}"))?;
    if !document.contains_key("transcripts") {
        document.insert(
            "transcripts",
            toml_edit::Item::Table(toml_edit::Table::new()),
        );
    }
    let section = document["transcripts"]
        .as_table_mut()
        .ok_or("[transcripts] must be a table")?;
    section.insert("archive", toml_edit::value(change.archive));
    if let Some(days) = change.archive_after_inactive_days {
        section.remove("archive_after_days");
        section.insert(
            "archive_after_inactive_days",
            toml_edit::value(i64::from(days)),
        );
    }
    if let Some(providers) = &change.providers {
        let mut array = toml_edit::Array::new();
        for provider in providers {
            array.push(provider.label());
        }
        section.insert("providers", toml_edit::value(array));
    }
    let rendered = document.to_string();
    let config = TranscriptsConfig::parse(&rendered)?;
    super::super::ensure_private_directory(host_dir)
        .map_err(|error| format!("cannot create the transcript state directory: {error}"))?;
    crate::atomic_file::with_synced_temporary(&path, rendered.as_bytes(), |temporary| {
        fs::rename(temporary, &path)
    })
    .map_err(|error| format!("cannot write the transcript settings: {error}"))?;
    super::super::sync_directory(host_dir);
    Ok(config)
}
