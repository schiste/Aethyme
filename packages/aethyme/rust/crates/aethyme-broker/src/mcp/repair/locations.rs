use super::*;

impl TargetKind {
    pub fn agent(self) -> &'static str {
        match self {
            TargetKind::CodexToml => "codex",
            TargetKind::ClaudeUser | TargetKind::ProjectJson => "claude",
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            TargetKind::CodexToml => "codex",
            TargetKind::ClaudeUser => "claude",
            TargetKind::ProjectJson => "project",
        }
    }
}

impl Locations {
    /// From the environment: `HOME`, `CODEX_HOME`, and the checkout holding
    /// `cwd`. `codex`/`claude` override the derived paths.
    pub fn discover(cwd: Option<&Path>, codex: Option<PathBuf>, claude: Option<PathBuf>) -> Self {
        let home = std::env::var_os("HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from);
        let codex = codex.or_else(|| {
            std::env::var_os("CODEX_HOME")
                .filter(|value| !value.is_empty())
                .map(|dir| PathBuf::from(dir).join("config.toml"))
                .or_else(|| home.as_ref().map(|home| home.join(".codex/config.toml")))
        });
        let claude = claude.or_else(|| home.as_ref().map(|home| home.join(".claude.json")));
        let project = cwd
            .and_then(super::super::config::repository_anchor)
            .map(|(checkout, _)| {
                let file = checkout.join(".mcp.json");
                (checkout, file)
            });
        Self {
            home,
            codex,
            claude,
            project,
        }
    }

    /// The targets for `agent` (`codex`, `claude`, or every one).
    pub fn targets(&self, agent: Option<&str>) -> Vec<Target> {
        let mut targets = Vec::new();
        let wants = |name: &str| agent.is_none_or(|agent| agent == name);
        if wants("codex")
            && let Some(path) = &self.codex
        {
            targets.push(Target {
                kind: TargetKind::CodexToml,
                path: path.clone(),
                writable: true,
                not_writable_reason: None,
            });
        }
        if wants("claude") {
            if let Some(path) = &self.claude {
                targets.push(Target {
                    kind: TargetKind::ClaudeUser,
                    path: path.clone(),
                    writable: true,
                    not_writable_reason: None,
                });
            }
            if let Some((checkout, path)) = &self.project
                && path.exists()
            {
                let tracked = is_tracked(checkout, ".mcp.json");
                targets.push(Target {
                    kind: TargetKind::ProjectJson,
                    path: path.clone(),
                    writable: !tracked,
                    not_writable_reason: tracked.then_some("tracked_repository_file"),
                });
            }
        }
        targets
    }
}
