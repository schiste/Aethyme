//! Reading the settings file into a configuration.

use super::*;

impl TranscriptsConfig {
    /// Parse a settings file. A file without `[transcripts]` is the default
    /// (enabled). The `archive_after_inactive_days*` names win over the
    /// older `archive_after_days*` names whatever their order.
    pub fn parse(text: &str) -> Result<Self, String> {
        let table: toml::Table = toml::from_str(text)
            .map_err(|error| format!("settings are not valid TOML: {error}"))?;
        let mut config = Self::default();
        let Some(section) = table.get("transcripts") else {
            return Ok(config);
        };
        let Some(section) = section.as_table() else {
            return Err("[transcripts] must be a table".into());
        };
        let mut legacy_days = None;
        let mut legacy_days_claude = None;
        let mut inactive_days = None;
        let mut inactive_days_claude = None;
        for (key, value) in section {
            match key.as_str() {
                "archive" => {
                    config.archive = value
                        .as_bool()
                        .ok_or("transcripts.archive must be true or false")?;
                    config.enabled_source = EnabledSource::Settings;
                }
                "archive_after_days" => legacy_days = Some(days(key, value)?),
                "archive_after_days_claude" => legacy_days_claude = Some(days(key, value)?),
                "archive_after_inactive_days" => inactive_days = Some(days(key, value)?),
                "archive_after_inactive_days_claude" => {
                    inactive_days_claude = Some(days(key, value)?);
                }
                "providers" => {
                    let Some(items) = value.as_array() else {
                        return Err("transcripts.providers must be a list".into());
                    };
                    let mut providers = Vec::new();
                    for item in items {
                        let provider = item.as_str().and_then(Provider::parse).ok_or(
                            "transcripts.providers entries must be \"codex\" or \"claude\"",
                        )?;
                        if !providers.contains(&provider) {
                            providers.push(provider);
                        }
                    }
                    config.providers = providers;
                }
                "codex_home" => config.codex_home = Some(absolute_path(key, value)?),
                "claude_home" => config.claude_home = Some(absolute_path(key, value)?),
                "repositories" => {
                    let Some(items) = value.as_array() else {
                        return Err("transcripts.repositories must be a list".into());
                    };
                    config.repositories = items
                        .iter()
                        .map(|item| absolute_path(key, item))
                        .collect::<Result<_, _>>()?;
                }
                "bytes_per_second" => config.bytes_per_second = positive_integer(key, value, 1)?,
                "free_space_floor_bytes" => {
                    config.free_space_floor_bytes = positive_integer(key, value, 0)?;
                }
                other => return Err(format!("unknown setting transcripts.{other}")),
            }
        }
        if let Some(days) = inactive_days.or(legacy_days) {
            config.archive_after_inactive_days = days;
        }
        if let Some(days) = inactive_days_claude.or(legacy_days_claude) {
            config.archive_after_inactive_days_claude = days;
        }
        Ok(config)
    }

    /// The host's settings; the default (on) when the file does not exist.
    pub fn load(host_dir: &Path) -> Result<Self, String> {
        let path = host_dir.join(SETTINGS_FILE);
        match fs::read_to_string(&path) {
            Ok(text) => Self::parse(&text).map_err(|error| format!("transcript settings: {error}")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(format!("cannot read the transcript settings: {error}")),
        }
    }
}
