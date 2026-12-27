//! Loading the file rule policy.

use super::*;

impl FileRulesPolicy {
    /// Parse the policy out of a whole `.aethyme/config.toml`, strictly: no
    /// file or no table is the default; an unknown key or invalid value is an
    /// error.
    pub fn parse_strict(text: Option<&str>) -> Result<Self, String> {
        let Some(text) = text else {
            return Ok(Self::default());
        };
        let value: toml::Value = text
            .parse()
            .map_err(|error| format!("invalid .aethyme/config.toml: {error}"))?;
        let review = value.get("review");
        let mut policy = match review.and_then(|review| review.get("file_rules")) {
            Some(table) => {
                let mut policy: Self = table.clone().try_into().map_err(|error| {
                    format!("invalid {FILE_RULES_TABLE} in .aethyme/config.toml: {error}")
                })?;
                policy.configured = true;
                policy
            }
            None => Self::default(),
        };
        if policy.max_functions == 0 || policy.max_lines == 0 {
            return Err(format!(
                "invalid {FILE_RULES_TABLE} in .aethyme/config.toml: max_functions and \
                 max_lines must be above zero"
            ));
        }
        policy.classification_excludes = classification_excludes(review);
        Ok(policy)
    }

    /// The policy `broker push` and `broker submit` apply. The policy is read
    /// from the default branch, so refusing on an invalid table would refuse
    /// every push, including the one that fixes it. An invalid table is a
    /// loud warning instead: every key that parses keeps its value, every key
    /// that does not (and every unknown key) falls back to its default, and
    /// the warning names the parse error.
    pub fn from_config_text(text: Option<&str>) -> (Self, Option<String>) {
        let error = match Self::parse_strict(text) {
            Ok(policy) => return (policy, None),
            Err(error) => error,
        };
        let value: Option<toml::Value> = text.and_then(|text| text.parse().ok());
        let review = value.as_ref().and_then(|value| value.get("review"));
        let table = review.and_then(|review| review.get("file_rules"));
        let mut policy = Self {
            configured: table.is_some(),
            classification_excludes: classification_excludes(review),
            ..Self::default()
        };
        let get = |key: &str| table.and_then(|table| table.get(key)).cloned();
        let limit = |key: &str| {
            get(key)
                .and_then(|value| value.as_integer())
                .and_then(|value| u64::try_from(value).ok())
                .filter(|value| *value > 0)
        };
        let level = |key: &str| get(key).and_then(|value| value.try_into::<FileRuleLevel>().ok());
        if let Some(value) = limit("max_functions") {
            policy.max_functions = value;
        }
        if let Some(value) = limit("max_lines") {
            policy.max_lines = value;
        }
        if let Some(value) = level("functions_level") {
            policy.functions_level = value;
        }
        if let Some(value) = level("lines_level") {
            policy.lines_level = value;
        }
        if let Some(value) = get("rust").and_then(|value| value.as_bool()) {
            policy.rust = value;
        }
        if let Some(paths) = get("exclude_paths").and_then(|value| value.try_into().ok()) {
            policy.exclude_paths = paths;
        }
        (
            policy,
            Some(format!(
                "{error}; keys that could not be read use their defaults until the table is \
                 fixed"
            )),
        )
    }

    /// Whether neither rule measures anything.
    pub fn is_off(&self) -> bool {
        self.functions_level == FileRuleLevel::Off && self.lines_level == FileRuleLevel::Off
    }

    /// Whether `path` is checked: a supported language, not excluded.
    pub fn applies_to(&self, path: &str) -> bool {
        (aethyme_quality::code_shape_scan::is_supported(Path::new(path))
            || (rust::enabled(self.rust) && rust::supported(path)))
            && !default_excluded(path)
            && !self
                .exclude_paths
                .iter()
                .chain(&self.classification_excludes)
                .any(|pattern| path_matches(pattern, path))
    }
}
