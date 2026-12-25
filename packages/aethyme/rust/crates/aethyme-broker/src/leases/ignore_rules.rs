//! Paths that never become implicit leases.

use super::*;

impl LeaseIgnoreRules {
    /// Load extra rules from the repository's `.aethyme/config.toml`, read
    /// like `[promote]` and `[delivery]`: as committed on the fetched default
    /// branch, else the main checkout's file. So a merged rule takes effect
    /// without anyone pulling the main checkout. Missing or unparseable
    /// config degrades to the defaults — ignore rules must never make the
    /// broker unusable.
    pub fn load(main_root: &Path) -> Self {
        crate::merge::repository_config_text(main_root)
            .map(|text| Self::from_config_text(&text))
            .unwrap_or_default()
    }

    /// Parse `[leases] ignore` from a config file's text.
    pub fn from_config_text(text: &str) -> Self {
        let mut rules = Self::default();
        let Ok(value) = text.parse::<toml::Value>() else {
            return rules;
        };
        if let Some(entries) = value
            .get("leases")
            .and_then(|leases| leases.get("ignore"))
            .and_then(|ignore| ignore.as_array())
        {
            for entry in entries.iter().filter_map(|entry| entry.as_str()) {
                if let Some(prefix) = entry.strip_suffix('/') {
                    rules.extra_prefixes.push(format!("{prefix}/"));
                } else if entry.contains('/') {
                    rules
                        .extra_paths
                        .push(entry.trim_start_matches("./").to_string());
                } else {
                    rules.extra_filenames.push(entry.to_string());
                }
            }
        }
        rules
    }

    pub fn is_ignored(&self, repo_relative: &str) -> bool {
        let filename = repo_relative.rsplit('/').next().unwrap_or(repo_relative);
        if DEFAULT_IGNORED_FILENAMES.contains(&filename)
            || self.extra_filenames.iter().any(|f| f == filename)
            || self.extra_paths.iter().any(|path| path == repo_relative)
        {
            return true;
        }
        DEFAULT_IGNORED_PREFIXES
            .iter()
            .any(|prefix| repo_relative.starts_with(prefix))
            || self
                .extra_prefixes
                .iter()
                .any(|prefix| repo_relative.starts_with(prefix.as_str()))
    }
}
