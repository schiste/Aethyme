use super::*;

impl Wiring {
    pub(super) fn url(&self, name: &str) -> String {
        format!("http://127.0.0.1:{}/mcp/{name}", self.port)
    }

    /// Every entry name to wire, with whether its replaced entry is kept.
    pub(super) fn entries(&self) -> Vec<(String, bool)> {
        let mut entries: Vec<(String, bool)> = self
            .servers
            .iter()
            .map(|name| (name.clone(), self.repo_entry))
            .collect();
        if self.replace_plugin_playwright
            && !entries.iter().any(|(name, _)| name == PLAYWRIGHT_ENTRY)
        {
            entries.push((PLAYWRIGHT_ENTRY.to_string(), false));
        }
        entries
    }

    pub(super) fn bearer_value(&self, claude: bool) -> String {
        match (&self.literal_token, claude) {
            (Some(token), _) => format!("Bearer {token}"),
            (None, true) => format!("Bearer ${{{TOKEN_ENV}}}"),
            (None, false) => String::new(),
        }
    }
}

pub(super) fn change(
    entry: &str,
    action: &'static str,
    state: &'static str,
    reason: Option<&'static str>,
) -> Change {
    Change {
        entry: entry.to_string(),
        action,
        state,
        reason,
    }
}
