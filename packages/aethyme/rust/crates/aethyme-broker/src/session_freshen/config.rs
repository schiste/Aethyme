//! Reading `[session_freshen]`.

use super::*;

impl FreshenConfig {
    /// A key of the wrong type keeps its default and is reported.
    pub(crate) fn from_config_text(text: &str) -> (Self, Option<String>) {
        let mut config = Self::default();
        let root = match toml::from_str::<toml::Value>(text) {
            Ok(root) => root,
            Err(error) => return (config, Some(format!("cannot parse config: {error}"))),
        };
        let Some(table) = root.get("session_freshen") else {
            return (config, None);
        };
        let Some(table) = table.as_table() else {
            return (config, Some("[session_freshen] is not a table".into()));
        };
        let mut problems = Vec::new();
        match table.get("mode").map(|value| value.as_str()) {
            None | Some(Some("auto")) => {}
            Some(Some("off")) => config.enabled = false,
            _ => problems.push("mode must be \"auto\" or \"off\""),
        }
        for (key, slot, problem) in [
            (
                "behind_threshold_commits",
                &mut config.behind_threshold_commits,
                "behind_threshold_commits must be a positive integer",
            ),
            (
                "behind_threshold_hours",
                &mut config.behind_threshold_hours,
                "behind_threshold_hours must be a positive integer",
            ),
        ] {
            if let Some(value) = table.get(key) {
                match value.as_integer().and_then(|n| u64::try_from(n).ok()) {
                    Some(n) if n >= 1 => *slot = n,
                    _ => problems.push(problem),
                }
            }
        }
        let problem =
            (!problems.is_empty()).then(|| format!("[session_freshen]: {}", problems.join("; ")));
        (config, problem)
    }

    /// Whether a branch missing `behind` first-parent default-branch commits,
    /// the oldest committed at `oldest_secs`, is stale at `now_secs`.
    pub(crate) fn stale(
        &self,
        behind: u64,
        oldest_secs: Option<i64>,
        now_secs: i64,
    ) -> Option<&'static str> {
        if behind > self.behind_threshold_commits {
            return Some("commits");
        }
        let hours = i64::try_from(self.behind_threshold_hours).unwrap_or(i64::MAX);
        let window = hours.saturating_mul(3600);
        (behind > 0 && oldest_secs.is_some_and(|oldest| now_secs.saturating_sub(oldest) > window))
            .then_some("age")
    }
}
