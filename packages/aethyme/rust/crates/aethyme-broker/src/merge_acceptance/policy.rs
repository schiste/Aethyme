//! Reading the acceptance policy.

use super::*;

impl Policy {
    pub(super) fn parse(text: &str) -> Result<Self, String> {
        let config: toml::Value = text.parse::<toml::Value>().map_err(|err| err.to_string())?;
        let Some(section) = config.get("merge_acceptance") else {
            return Ok(Self::default());
        };
        let policy: Self = section
            .clone()
            .try_into()
            .map_err(|err: toml::de::Error| err.to_string())?;
        if policy
            .required_gates
            .iter()
            .chain(&policy.required_reviews)
            .any(|name| name.trim().is_empty() || name.trim() != name)
        {
            return Err("required gate and review names must be nonempty and trimmed".into());
        }
        Ok(policy)
    }

    pub(super) fn active(&self) -> bool {
        !self.required_gates.is_empty() || !self.required_reviews.is_empty()
    }
}
