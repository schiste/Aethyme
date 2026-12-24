//! Loading the trigger policy.

use super::*;

impl ReviewTriggerPolicy {
    /// Load from `.aethyme/config.toml`, defaulting to disabled when the file or
    /// the table is absent.
    ///
    /// A *newer* schema refuses rather than falling back to the default. The
    /// default is "review nothing", and silently reviewing nothing because a
    /// policy was written for a later broker is the one failure this must not
    /// have.
    pub fn load(root: &Path) -> Result<Self, ReviewTriggerError> {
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
    pub(crate) fn from_toml_str(text: &str, display: &str) -> Result<Self, ReviewTriggerError> {
        let value: toml::Value = text.parse().map_err(|source| ReviewTriggerError::Parse {
            path: display.to_string(),
            source,
        })?;
        let Some(table) = value.get("review").and_then(|review| review.get("trigger")) else {
            return Ok(Self::default());
        };
        let mut policy: Self =
            table
                .clone()
                .try_into()
                .map_err(|source| ReviewTriggerError::Parse {
                    path: display.to_string(),
                    source,
                })?;
        if let Some(comments) = value
            .get("review")
            .and_then(|review| review.get("comments"))
        {
            policy.comment_templates =
                comments
                    .clone()
                    .try_into()
                    .map_err(|source| ReviewTriggerError::Parse {
                        path: display.to_string(),
                        source,
                    })?;
        }
        policy.validate(display)?;
        policy.refuse_rule_labels_that_exempt(&value, display)?;
        Ok(policy)
    }

    /// A rule may not write a label `[review.boundaries]` treats as an
    /// exemption. A rule's label is applied by the broker whenever its
    /// conditions hold, so the label would exempt the change automatically and
    /// the human decision an exemption stands for would never be made.
    fn refuse_rule_labels_that_exempt(
        &self,
        value: &toml::Value,
        path: &str,
    ) -> Result<(), ReviewTriggerError> {
        let review = value.get("review");
        let exempt: Vec<&str> = review
            .and_then(|review| review.get("boundaries"))
            .and_then(|boundaries| boundaries.get("exempt_labels"))
            .and_then(toml::Value::as_array)
            .map(|labels| labels.iter().filter_map(toml::Value::as_str).collect())
            .unwrap_or_default();
        if exempt.is_empty() {
            return Ok(());
        }
        let prefix = review
            .and_then(|review| review.get("projection"))
            .and_then(|projection| projection.get("label_prefix"))
            .and_then(toml::Value::as_str)
            .map_or_else(crate::pr_projection::default_label_prefix, str::to_string);
        for (index, rule) in self.rule.iter().enumerate() {
            for label in &rule.labels {
                let written = format!("{prefix}{label}");
                if let Some(clash) = exempt.iter().find(|exempt| {
                    let exempt = exempt.trim();
                    exempt.eq_ignore_ascii_case(label) || exempt.eq_ignore_ascii_case(&written)
                }) {
                    return Err(ReviewTriggerError::InvalidRule {
                        path: path.to_string(),
                        index,
                        reason: format!(
                            "label {label:?} is one of [review.boundaries] exempt_labels \
                             ({clash:?}); a rule would apply the exemption automatically, so only \
                             a person may add it"
                        ),
                    });
                }
            }
        }
        Ok(())
    }
}
