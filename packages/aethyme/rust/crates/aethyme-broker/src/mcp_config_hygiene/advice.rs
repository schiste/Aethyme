use super::*;

pub(super) fn advice_for(findings: &[McpConfigFinding]) -> Option<crate::StatusAdvice> {
    if findings.is_empty() {
        return None;
    }
    let mut servers: Vec<(&str, &str)> = findings
        .iter()
        .map(|finding| (finding.server.as_str(), finding.config_file.as_str()))
        .collect();
    servers.sort_unstable();
    servers.dedup();
    let files: Vec<&str> = servers
        .iter()
        .map(|(_, file)| *file)
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    let evidence = findings
        .iter()
        .take(EVIDENCE_LIMIT)
        .map(|finding| {
            let owner = finding
                .owner
                .as_deref()
                .map(|owner| format!(" ({owner})"))
                .unwrap_or_default();
            format!(
                "{} in {} [{}] {}: {} {}{owner}",
                finding.server,
                finding.config_file,
                finding.scope,
                finding.field,
                finding.path,
                finding.problem()
            )
        })
        .chain((findings.len() > EVIDENCE_LIMIT).then(|| {
            format!(
                "{} more entries not listed",
                findings.len() - EVIDENCE_LIMIT
            )
        }))
        .collect();
    Some(crate::StatusAdvice {
        id: "mcp.config-broken-path",
        severity: crate::StatusAdviceSeverity::Warning,
        reason: "an agent MCP config entry points into a broker session worktree or at a missing path; the server fails with \"Transport closed\" once that path is removed, and Codex has no MCP reload",
        summary: format!(
            "{} MCP server entr{} in agent configs point into a session worktree or a missing path: point each at a stable checkout, then restart the agents that had it loaded",
            servers.len(),
            if servers.len() == 1 { "y" } else { "ies" }
        ),
        session_id: None,
        queue_entry_id: None,
        evidence,
        commands: files
            .iter()
            .take(3)
            .map(|file| format!("$EDITOR '{}'", file.replace('\'', "'\\''")))
            .collect(),
    })
}
