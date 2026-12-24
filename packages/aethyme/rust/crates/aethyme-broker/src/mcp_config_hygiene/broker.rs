use super::*;

impl crate::Broker {
    /// Findings for the user-level and repository MCP configs, with the
    /// sessions this repository knows named as owners.
    pub(crate) fn mcp_config_findings(&self) -> Vec<McpConfigFinding> {
        let Ok(plan) = self.worktree_root_plan() else {
            return Vec::new();
        };
        let sessions = self
            .store_ref()
            .live_sessions()
            .map(|sessions| {
                sessions
                    .into_iter()
                    .map(|session| (PathBuf::from(session.worktree_path), session.id))
                    .collect()
            })
            .unwrap_or_default();
        inspect(&Inputs {
            home: std::env::var_os("HOME").map(PathBuf::from),
            repository_root: self.main_root().to_path_buf(),
            containers: containers_of(&plan),
            sessions,
        })
    }

    /// One warning row naming every broken MCP entry; `None` when none is.
    pub(crate) fn mcp_config_advice(&self) -> Option<crate::StatusAdvice> {
        advice_for(&self.mcp_config_findings())
    }
}
