//! The repository's policy for opening a session pull request.

use super::*;

/// How a newly created session pull request should be opened.
///
/// The value comes from `[broker.pr] open_as` on the fetched default branch.
/// Missing configuration preserves the historical draft behavior.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SessionPullRequestOpenAs {
    Draft,
    Ready,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct SessionPullRequestPolicy {
    pub(super) open_as: SessionPullRequestOpenAs,
    pub(super) watch_on_start: bool,
}

impl Default for SessionPullRequestPolicy {
    fn default() -> Self {
        Self {
            open_as: SessionPullRequestOpenAs::Draft,
            watch_on_start: false,
        }
    }
}

impl SessionPullRequestPolicy {
    pub(super) fn from_config_text(text: &str) -> Result<Self, String> {
        let value = text
            .parse::<toml::Value>()
            .map_err(|error| format!(".aethyme/config.toml is invalid: {error}"))?;
        let Some(broker) = value.get("broker") else {
            return Ok(Self::default());
        };
        let broker = broker
            .as_table()
            .ok_or_else(|| "[broker] policy must be a table".to_string())?;
        let Some(pr) = broker.get("pr") else {
            return Ok(Self::default());
        };
        let pr = pr
            .as_table()
            .ok_or_else(|| "[broker.pr] policy must be a table".to_string())?;
        if let Some(key) = pr
            .keys()
            .find(|key| !matches!(key.as_str(), "open_as" | "watch_on_start"))
        {
            return Err(format!("[broker.pr] has unsupported key {key:?}"));
        }
        let open_as = match pr.get("open_as") {
            None => SessionPullRequestOpenAs::Draft,
            Some(value) => match value.as_str() {
                Some("draft") => SessionPullRequestOpenAs::Draft,
                Some("ready") => SessionPullRequestOpenAs::Ready,
                Some(_) => return Err("[broker.pr] open_as must be \"draft\" or \"ready\"".into()),
                None => return Err("[broker.pr] open_as must be a string".into()),
            },
        };
        let watch_on_start = match pr.get("watch_on_start") {
            None => false,
            Some(value) => value
                .as_bool()
                .ok_or_else(|| "[broker.pr] watch_on_start must be a boolean".to_string())?,
        };
        Ok(Self {
            open_as,
            watch_on_start,
        })
    }
}
