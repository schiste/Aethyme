//! Validating the classification terms of a rule.

use super::*;

impl ReviewTriggerRule {
    /// Reject what can be proven wrong at load: unknown tier or signal names,
    /// an empty or wildcard dimension, a malformed label, and a waive rule that
    /// requires a guarded signal (it could never waive anything).
    pub(super) fn validate_classification_terms(&self) -> Result<(), String> {
        for (key, value) in [("min_tier", &self.min_tier), ("max_tier", &self.max_tier)] {
            if let Some(value) = value
                && crate::SizeTier::parse(value).is_none()
            {
                return Err(format!(
                    "`{key} = {value:?}` is not a tier; use trivial, normal or large"
                ));
            }
        }
        for name in self.signals.iter().chain(&self.none_of_signals) {
            if !crate::SIGNAL_NAMES.contains(&name.as_str()) {
                return Err(format!(
                    "unknown signal {name:?}; known signals are {}",
                    crate::SIGNAL_NAMES.join(", ")
                ));
            }
        }
        for (key, names) in [
            ("groups_any", &self.groups_any),
            ("groups_all", &self.groups_all),
        ] {
            if let Some(bad) = names.iter().find(|name| {
                name.is_empty()
                    || !name.chars().all(|c| {
                        c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_')
                    })
            }) {
                return Err(format!(
                    "`{key}` names {bad:?}, which cannot be a `[review.boundaries]` group name"
                ));
            }
        }
        for dimension in self.require.iter().chain(&self.waive) {
            let trimmed = dimension.trim();
            if trimmed.is_empty() || trimmed.contains(['*', '?']) {
                return Err(format!(
                    "review type {dimension:?} is not a dimension name; name each one, \
                     there is no wildcard"
                ));
            }
        }
        for label in &self.labels {
            if label.is_empty()
                || !label
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':' | '.'))
            {
                return Err(format!(
                    "label {label:?} may only use letters, digits, `-`, `_`, `:` and `.`"
                ));
            }
        }
        if !self.waive.is_empty()
            && let Some(guarded) = self
                .signals
                .iter()
                .find(|name| AUTO_WAIVE_GUARDED_SIGNALS.contains(&name.as_str()))
        {
            return Err(format!(
                "`waive` with `signals = [{guarded:?}]` can never waive anything: the broker \
                 never auto-waives a change carrying `{guarded}`"
            ));
        }
        Ok(())
    }

    pub(crate) fn label(&self, index: usize) -> String {
        self.name.clone().unwrap_or_else(|| format!("rule {index}"))
    }
}
