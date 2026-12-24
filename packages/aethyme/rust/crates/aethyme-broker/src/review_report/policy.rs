//! Loading and validating the reporting policy.

use super::*;

impl Default for ReviewReportingPolicy {
    fn default() -> Self {
        Self {
            schema_version: REVIEW_REPORTING_SCHEMA_VERSION,
            severity: default_severity(),
            request_changes_at: None,
            coordinated: default_true(),
            require_location: default_true(),
            max_findings: default_max_findings(),
        }
    }
}

impl ReviewReportingPolicy {
    /// Load from `.aethyme/config.toml`, defaulting to the built-in ladder when
    /// the file or the table is absent.
    ///
    /// Absent means default, not disabled: there is no "report nothing" mode,
    /// because a review that reports nothing anywhere was not worth
    /// dispatching. A repository that wants no reviewers turns off
    /// `[review.routing]`.
    pub fn load(root: &Path) -> Result<Self, ReviewReportingError> {
        // `.aethyme/config.toml`, `.yaml` or `.yml` (#1223), as TOML text.
        let Some((path, text)) =
            aethyme_config::read_config_toml(&root.join(aethyme_config::CONFIG_DIR), "config")?
        else {
            return Ok(Self::default());
        };
        let display = path.display().to_string();
        let value: toml::Value = text.parse().map_err(|source| ReviewReportingError::Parse {
            path: display.clone(),
            source,
        })?;
        let Some(table) = value
            .get("review")
            .and_then(|review| review.get("reporting"))
        else {
            return Ok(Self::default());
        };
        let policy: Self =
            table
                .clone()
                .try_into()
                .map_err(|source| ReviewReportingError::Parse {
                    path: display.clone(),
                    source,
                })?;
        policy.validate(&display)?;
        Ok(policy)
    }

    fn validate(&self, path: &str) -> Result<(), ReviewReportingError> {
        if self.schema_version > REVIEW_REPORTING_SCHEMA_VERSION {
            return Err(ReviewReportingError::UnsupportedSchema {
                path: path.to_string(),
                found: self.schema_version,
                supported: REVIEW_REPORTING_SCHEMA_VERSION,
            });
        }
        if self.severity.is_empty() {
            return Err(ReviewReportingError::NoSeverities {
                path: path.to_string(),
            });
        }
        // Two rungs with one label make "most severe first" unorderable, and
        // the reviewer cannot be told which of them it meant.
        for (index, level) in self.severity.iter().enumerate() {
            if self.severity[..index]
                .iter()
                .any(|earlier| earlier.label == level.label)
            {
                return Err(ReviewReportingError::DuplicateSeverity {
                    path: path.to_string(),
                    label: level.label.clone(),
                });
            }
        }
        // A threshold naming an undeclared rung never fires, so every review
        // would quietly be a comment -- the failure is invisible at exactly the
        // moment the repository believed it had started blocking merges.
        if let Some(threshold) = &self.request_changes_at
            && self.index_of(threshold).is_none()
        {
            return Err(ReviewReportingError::UnknownThreshold {
                path: path.to_string(),
                label: threshold.clone(),
                declared: self
                    .severity
                    .iter()
                    .map(|level| level.label.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
            });
        }
        Ok(())
    }
}
