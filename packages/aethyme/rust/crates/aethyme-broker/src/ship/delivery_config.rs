//! Reading the `[delivery]` configuration.

use super::*;

impl RepositoryDeliveryConfig {
    pub fn from_config_text(text: &str) -> Result<Option<Self>, String> {
        let value = text
            .parse::<toml::Value>()
            .map_err(|error| format!(".aethyme/config.toml is invalid: {error}"))?;
        let Some(delivery) = value.get("delivery") else {
            return Ok(None);
        };
        let table: RepositoryDeliveryConfigTable = delivery
            .clone()
            .try_into()
            .map_err(|error| format!("[delivery] policy is invalid: {error}"))?;
        Ok(Some(Self {
            schema_version: REPOSITORY_DELIVERY_POLICY_SCHEMA_VERSION,
            push_session_branches: table.push_session_branches,
        }))
    }

    pub fn load(main_root: &Path) -> Result<Option<Self>, String> {
        // `.aethyme/config.toml`, `.yaml` or `.yml` (#1223), as TOML text.
        let Some((_, text)) =
            aethyme_config::read_config_toml(&main_root.join(aethyme_config::CONFIG_DIR), "config")
                .map_err(|error| error.to_string())?
        else {
            return Ok(None);
        };
        Self::from_config_text(&text)
    }
}
