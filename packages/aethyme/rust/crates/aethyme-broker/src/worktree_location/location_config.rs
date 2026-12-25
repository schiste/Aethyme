//! Reading the worktree location settings.

use super::*;

impl WorktreeLocationConfig {
    pub fn max_checkouts(&self) -> u32 {
        self.max_checkouts.unwrap_or(32)
    }

    pub fn min_free_bytes(&self) -> u64 {
        self.min_free_bytes
            .unwrap_or(crate::disk_headroom::DEFAULT_GATE_HEADROOM_BYTES)
    }

    /// `[worktrees]` from configuration text; `Ok(None)` when absent.
    pub fn from_config_text(text: &str) -> Result<Option<Self>, String> {
        let value = text
            .parse::<toml::Value>()
            .map_err(|error| format!(".aethyme/config.toml is invalid: {error}"))?;
        let Some(section) = value.get("worktrees") else {
            return Ok(None);
        };
        let mut config: Self = section
            .clone()
            .try_into()
            .map_err(|error| format!("[worktrees] is invalid: {error}"))?;
        if let Some(root) = &config.root
            && !root.is_absolute()
        {
            return Err(format!(
                "[worktrees] root must be an absolute path, got {}",
                root.display()
            ));
        }
        validate_sparse_paths(&mut config.sparse_paths)?;
        Ok(Some(config))
    }

    /// The configured section for the repository at `main_root`.
    pub fn load(main_root: &Path) -> Result<Option<Self>, String> {
        match crate::merge::repository_config_checked(main_root)
            .map_err(|error| error.to_string())?
        {
            Some((text, _)) => Self::from_config_text(&text),
            None => Ok(None),
        }
    }
}
