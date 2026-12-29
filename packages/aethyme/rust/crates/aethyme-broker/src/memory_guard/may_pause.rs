//! Which processes may be paused, from their command lines.

/// Programs that hold locks others wait for, or carry the agent's own
/// connection. Any program named `aethyme...` is spared too.
const SPARED: &[&str] = &[
    "git", "gh", "jj", "ssh", "tmux", "screen", "claude", "codex",
];

/// The program's name from a command line.
pub(super) fn program(command: &str) -> &str {
    let first = command.split_whitespace().next().unwrap_or_default();
    first.rsplit('/').next().unwrap_or(first)
}

/// Whether the first process of `lineage` may be paused. The rest are its
/// ancestors up to, and including, the agent.
pub(super) fn may_pause(lineage: &[String]) -> bool {
    let Some((own, ancestors)) = lineage.split_first() else {
        return false;
    };
    let name = program(own);
    !ancestors.is_empty()
        && !name.starts_with("aethyme")
        && !SPARED.contains(&name)
        && crate::mcp_processes::agent_kind(own).is_none()
        // An MCP server and the browser it drives serve the agent itself.
        && !lineage
            .iter()
            .any(|command| crate::mcp_processes::classify_server(command).is_some())
}
