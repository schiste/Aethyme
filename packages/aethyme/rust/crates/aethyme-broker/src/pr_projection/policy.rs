//! Loading and validating the projection policy.

use super::*;

impl PrProjectionPolicy {
    /// Load from `.aethyme/config.toml`, defaulting to disabled when the file or
    /// the table is absent.
    pub fn load(root: &Path) -> Result<Self, PrProjectionError> {
        // `.aethyme/config.toml`, `.yaml` or `.yml` (#1223), as TOML text.
        let Some((path, text)) =
            aethyme_config::read_config_toml(&root.join(aethyme_config::CONFIG_DIR), "config")?
        else {
            return Ok(Self::default());
        };
        let display = path.display().to_string();
        let value: toml::Value = text.parse().map_err(|source| PrProjectionError::Parse {
            path: display.clone(),
            source,
        })?;
        let Some(table) = value
            .get("review")
            .and_then(|review| review.get("projection"))
        else {
            return Ok(Self::default());
        };
        let policy: Self = table
            .clone()
            .try_into()
            .map_err(|source| PrProjectionError::Parse {
                path: display.clone(),
                source,
            })?;
        policy.validate(&display)?;
        Ok(policy)
    }

    fn validate(&self, path: &str) -> Result<(), PrProjectionError> {
        if self.schema_version > PR_PROJECTION_SCHEMA_VERSION {
            return Err(PrProjectionError::UnsupportedSchema {
                path: path.to_string(),
                found: self.schema_version,
                supported: PR_PROJECTION_SCHEMA_VERSION,
            });
        }
        // An empty prefix would make every label in the repository look like
        // one of ours, and reconciliation would remove all of them.
        if self.label_prefix.trim().is_empty() {
            return Err(PrProjectionError::EmptyLabelPrefix {
                path: path.to_string(),
            });
        }
        Ok(())
    }
}
