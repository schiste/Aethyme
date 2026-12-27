use super::*;

pub(crate) fn inspect(inputs: &Inputs) -> Vec<McpConfigFinding> {
    let _span = crate::phase_telemetry::span("mcp_config_inspect");
    let mut sources: Vec<PathBuf> = Vec::new();
    if let Some(home) = &inputs.home {
        sources.push(home.join(".codex/config.toml"));
        sources.push(home.join(".claude.json"));
    }
    sources.push(inputs.repository_root.join(".mcp.json"));
    let mut findings = Vec::new();
    for file in sources {
        let Some(entries) = load(&file) else { continue };
        for entry in entries.iter() {
            check_entry(inputs, &file, entry, &mut findings);
        }
    }
    crate::phase_telemetry::add("mcp_config_findings", std::time::Duration::ZERO);
    findings
}

/// The environment-resolved form, for callers without a broker open
/// (`aethyme deploy verify`).
pub fn inspect_for_repository(repository_root: &Path) -> Vec<McpConfigFinding> {
    let repo = crate::git::GitRepo::discover(repository_root).ok();
    let common = repo.as_ref().and_then(|repo| repo.git_common_dir().ok());
    let plan =
        crate::broker::lifecycle::plan_worktree_root_for(repository_root, common.as_deref(), None);
    inspect(&Inputs {
        home: std::env::var_os("HOME").map(PathBuf::from),
        repository_root: repository_root.to_path_buf(),
        containers: containers_of(&plan),
        sessions: Vec::new(),
    })
}

/// Every directory a session worktree of any repository on this host can sit
/// under, as far as this repository's root plan can tell.
pub(crate) fn containers_of(plan: &crate::WorktreeRootPlan) -> Vec<PathBuf> {
    let mut containers: Vec<PathBuf> = Vec::new();
    let candidates = [
        plan.root_container.clone(),
        plan.host_state_fallback_root
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf),
        Some(plan.legacy_fallback_root.clone()),
    ];
    for candidate in candidates.into_iter().flatten() {
        if !containers.contains(&candidate) {
            containers.push(candidate);
        }
    }
    // A layout without a keyed container still places this repository's own
    // worktrees under the preferred root.
    if plan.root_container.is_none()
        && let Some(root) = &plan.preferred_root
        && !containers.contains(root)
    {
        containers.push(root.clone());
    }
    containers
}
