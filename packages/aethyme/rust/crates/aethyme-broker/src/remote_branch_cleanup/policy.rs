//! The repository's remote-branch policy.

use super::*;

impl Default for RemoteBranchPolicy {
    fn default() -> Self {
        Self {
            delete_merged: false,
            scan_per_run: DEFAULT_SCAN_PER_RUN,
            max_deletions_per_run: DEFAULT_MAX_DELETIONS_PER_RUN,
        }
    }
}

impl RemoteBranchPolicy {
    pub(crate) fn from_config_text(text: &str) -> Result<Self, String> {
        let value = text
            .parse::<toml::Value>()
            .map_err(|error| format!(".aethyme/config.toml is invalid: {error}"))?;
        let Some(table) = value.get("remote_branches") else {
            return Ok(Self::default());
        };
        let table = table
            .as_table()
            .ok_or_else(|| "[remote_branches] must be a table".to_string())?;
        let mut policy = Self::default();
        for (key, value) in table {
            match key.as_str() {
                "delete_merged" => {
                    policy.delete_merged = value.as_bool().ok_or_else(|| {
                        "[remote_branches] delete_merged must be true or false".to_string()
                    })?;
                }
                "scan_per_run" | "max_deletions_per_run" => {
                    let bound = value
                        .as_integer()
                        .and_then(|bound| usize::try_from(bound).ok())
                        .filter(|bound| (1..=MAX_PER_RUN).contains(bound))
                        .ok_or_else(|| {
                            format!(
                                "[remote_branches] {key} must be an integer from 1 to {MAX_PER_RUN}"
                            )
                        })?;
                    if key == "scan_per_run" {
                        policy.scan_per_run = bound;
                    } else {
                        policy.max_deletions_per_run = bound;
                    }
                }
                other => return Err(format!("[remote_branches] has unsupported key {other:?}")),
            }
        }
        Ok(policy)
    }
}
