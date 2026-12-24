//! Loading and validating the policy.

use super::*;

impl ChangeClassificationPolicy {
    /// Load from `.aethyme/config.toml`; an absent file or table is the
    /// documented default. A newer schema refuses rather than defaulting.
    pub fn load(root: &Path) -> Result<Self, ChangeClassificationError> {
        // `.aethyme/config.toml`, `.yaml` or `.yml` (#1223), as TOML text.
        let Some((path, text)) =
            aethyme_config::read_config_toml(&root.join(aethyme_config::CONFIG_DIR), "config")?
        else {
            return Ok(Self::default());
        };
        let display = path.display().to_string();
        Self::from_toml_str(&text, &display)
    }

    /// Parse the policy out of a whole `.aethyme/config.toml`.
    pub fn from_toml_str(text: &str, display: &str) -> Result<Self, ChangeClassificationError> {
        let value: toml::Value =
            text.parse()
                .map_err(|source| ChangeClassificationError::Parse {
                    path: display.to_string(),
                    source,
                })?;
        let review = value.get("review");
        let mut policy: Self = match review.and_then(|review| review.get("classification")) {
            Some(table) => {
                table
                    .clone()
                    .try_into()
                    .map_err(|source| ChangeClassificationError::Parse {
                        path: display.to_string(),
                        source,
                    })?
            }
            None => Self::default(),
        };
        policy.contract_doc_configured = review
            .and_then(|review| review.get("classification"))
            .and_then(|table| table.get("contract_doc"))
            .is_some();
        if let Some(pr_size) = review.and_then(|review| review.get("pr_size")) {
            let pr_size: PrSizeConfig =
                pr_size
                    .clone()
                    .try_into()
                    .map_err(|source| ChangeClassificationError::Parse {
                        path: display.to_string(),
                        source,
                    })?;
            policy.pr_size = SizeBounds {
                max_files: pr_size.max_files,
                max_changed_lines: pr_size.max_changed_lines,
            };
            policy.pr_size_level = pr_size.level;
            policy.pr_size_configured = true;
        }
        if let Some(table) = review.and_then(|review| review.get("boundaries")) {
            policy.boundaries =
                Some(crate::BoundaryPolicy::from_value(table).map_err(|message| {
                    ChangeClassificationError::Boundaries {
                        path: display.to_string(),
                        message,
                    }
                })?);
        }
        policy.validate(display)?;
        Ok(policy)
    }

    fn validate(&self, path: &str) -> Result<(), ChangeClassificationError> {
        if self.schema_version > CHANGE_CLASSIFICATION_SCHEMA_VERSION {
            return Err(ChangeClassificationError::UnsupportedSchema {
                path: path.to_string(),
                found: self.schema_version,
                supported: CHANGE_CLASSIFICATION_SCHEMA_VERSION,
            });
        }
        let positive = |bounds: SizeBounds| bounds.max_files > 0 && bounds.max_changed_lines > 0;
        if !positive(self.pr_size) {
            return Err(ChangeClassificationError::InvalidBounds {
                path: path.to_string(),
                key: "[review] pr_size",
            });
        }
        if !positive(self.trivial)
            || self.trivial.max_files > self.pr_size.max_files
            || self.trivial.max_changed_lines > self.pr_size.max_changed_lines
        {
            return Err(ChangeClassificationError::InvalidBounds {
                path: path.to_string(),
                key: "[review.classification] trivial",
            });
        }
        Ok(())
    }

    pub(super) fn excluded_from_size(&self, path: &str) -> bool {
        let lockfile = self.exclude_lockfiles
            && DEFAULT_SIZE_EXCLUDES
                .iter()
                .any(|pattern| path_matches(pattern, path));
        lockfile
            || self
                .exclude_paths
                .iter()
                .any(|pattern| path_matches(pattern, path))
    }
}
