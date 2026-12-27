//! Reading `[promote]` from the repository configuration.

use super::*;

fn invalid_promote_mode_warning(value: Option<&str>) -> String {
    let detail = value
        .map(|value| format!("unknown value `{value}`"))
        .unwrap_or_else(|| "expected a string".to_string());
    format!(
        "invalid [promote].mode ({detail}); local promotion was removed and the setting is \
         ignored. Delete it."
    )
}

impl PromoteConfig {
    /// Load `[promote]` with the same trust rule as the push policy.
    ///
    /// The configuration committed on the fetched default branch wins when it
    /// exists; the main checkout's working-tree file is the fallback. As fresh
    /// as the last fetch; never fetches.
    pub fn load(main_root: &Path) -> Self {
        Self::load_with_warning(main_root).0
    }

    pub(crate) fn load_with_warning(main_root: &Path) -> (Self, Option<String>) {
        match repository_config_checked(main_root) {
            Ok(Some((text, _))) => Self::from_text(Some(&text)),
            Ok(None) => Self::from_text(None),
            Err(error) => (
                Self {
                    branch: DEFAULT_INTEGRATION_BRANCH.to_string(),
                    ignored_promotion_setting: None,
                    ignored_break_glass_setting: None,
                },
                Some(format!(
                    "repository configuration is unresolved ({})",
                    error.code()
                )),
            ),
        }
    }

    pub(crate) fn from_text(text: Option<&str>) -> (Self, Option<String>) {
        let mut config = Self {
            branch: DEFAULT_INTEGRATION_BRANCH.to_string(),
            ignored_promotion_setting: None,
            ignored_break_glass_setting: None,
        };
        let mut warning = None;
        let Some(text) = text else {
            return (config, warning);
        };
        let value = match text.parse::<toml::Value>() {
            Ok(value) => value,
            Err(error) => {
                warning = Some(format!("repository configuration is invalid ({error})"));
                return (config, warning);
            }
        };
        if let Some(promote) = value.get("promote") {
            if let Some(branch) = promote.get("branch").and_then(|v| v.as_str()) {
                config.branch = branch.to_string();
            }
            if let Some(mode) = promote.get("mode") {
                match mode.as_str() {
                    Some(value @ ("auto" | "manual")) => {
                        config.ignored_promotion_setting = Some(format!("mode = \"{value}\""));
                    }
                    Some("verify-only" | "none" | "off") => {}
                    Some(value) => warning = Some(invalid_promote_mode_warning(Some(value))),
                    None => warning = Some(invalid_promote_mode_warning(None)),
                }
            }
            if config.ignored_promotion_setting.is_none()
                && promote
                    .get("promote_on_submit")
                    .and_then(toml::Value::as_bool)
                    == Some(true)
            {
                config.ignored_promotion_setting = Some("promote_on_submit = true".to_string());
            }
        }
        if let Some(value) = value
            .get("publication")
            .and_then(|publication| publication.get("allow_break_glass"))
        {
            config.ignored_break_glass_setting = Some(format!("allow_break_glass = {value}"));
        }
        (config, warning)
    }
}
