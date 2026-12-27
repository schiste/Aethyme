//! Reading the trusted automation issue policy.

use super::*;

impl AutomationIssuesPolicy {
    /// Parse `.aethyme/config.toml` text. No `[automation]` table denies; an
    /// invalid one is an error, so a typo never silently grants or denies.
    pub fn from_config_text(text: &str) -> Result<Self, String> {
        let value = text
            .parse::<toml::Value>()
            .map_err(|error| format!(".aethyme/config.toml is invalid: {error}"))?;
        let Some(table) = value.get("automation") else {
            return Ok(Self::default());
        };
        let table: AutomationTable = table
            .clone()
            .try_into()
            .map_err(|error| format!("[automation] policy is invalid: {error}"))?;
        let allow = match table.issues.as_deref() {
            None | Some("deny") => false,
            Some("allow") => true,
            Some(other) => {
                return Err(format!(
                    "[automation] issues = {other:?} is invalid; expected \"allow\" or \"deny\""
                ));
            }
        };
        Ok(Self {
            allow,
            labels: table.issue_labels,
            per_day: table.issues_per_day.unwrap_or(DEFAULT_ISSUES_PER_DAY),
            comment_interval_minutes: table
                .issue_comment_interval_minutes
                .unwrap_or(DEFAULT_COMMENT_INTERVAL_MINUTES),
            outcomes: outcome_rules(table.outcomes)?,
        })
    }

    /// The trusted policy: `.aethyme/config.toml` at the default branch's
    /// remote-tracking commit, never a worktree an agent could edit. No
    /// tracked default branch means deny.
    pub fn load_trusted(repo: &crate::GitRepo) -> Result<Self, String> {
        let Some(default) = crate::session_push::tracked_default(repo) else {
            return Ok(Self::default());
        };
        match repo
            .config_toml_at_commit(&default.commit, "config")
            .map_err(|error| error.to_string())?
        {
            Some(text) => Self::from_config_text(&text),
            None => Ok(Self::default()),
        }
    }
}
