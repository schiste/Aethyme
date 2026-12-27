//! Read-only warnings printed after a deploy or verify.

use super::*;

/// A deploy writes where it runs. Run in the primary checkout of a broker
/// repository, whose changes reach the default branch only through session
/// worktrees, its output is never committed from there: it stays modified
/// and keeps the main-checkout sync from moving those paths until the same
/// bytes are committed or the files are restored. Say so, with the steps.
pub(super) fn warn_primary_checkout_left_modified(repo: &Path) {
    let Ok(checkout) = aethyme_broker::GitRepo::discover(repo) else {
        return;
    };
    let is_primary = checkout
        .main_root()
        .ok()
        .and_then(|root| root.canonicalize().ok())
        .is_some_and(|root| repo.canonicalize().ok().as_deref() == Some(root.as_path()));
    if !is_primary || !repo.join(".aethyme/broker.db").exists() {
        return;
    }
    let Ok(dirty) = checkout.tracked_dirty_paths() else {
        return;
    };
    let generated = dirty
        .iter()
        .filter(|path| {
            aethyme_enhance::deploy::is_generated_artifact_path(path)
                || path.as_str() == ".aethyme/config.toml"
        })
        .collect::<Vec<_>>();
    if generated.is_empty() {
        return;
    }
    eprintln!(
        "warning: this deploy ran in the repository's primary checkout and left {} generated file(s) modified there; nothing commits from the primary checkout, so they stay modified until the same output is committed through a session worktree (`aethyme broker start ...`, then `aethyme deploy --generated-only --repo <worktree>` there, and merge it). The main-checkout sync replaces them once it can prove they are unedited generator output; edits belong in .aethyme/overrides/.",
        generated.len()
    );
}

/// Warn, never repair: a `core.hooksPath` naming a missing or hook-less
/// directory makes git skip every hook, including the gates this
/// deployment just enrolled, and nothing else reports it.
pub(super) fn warn_broken_hooks_path(repo: &Path) {
    if let Some(finding) = aethyme_broker::hooks::inspect_hooks_path(repo) {
        eprintln!("warning: {}", finding.message());
        eprintln!("  resolved: {}", finding.resolved);
        eprintln!("  fix: {}", finding.fix);
    }
}

/// A broken agent MCP config does not fail verification: it lives in the
/// user's home, not in the repository. Read-only.
pub(super) fn warn_broken_mcp_configs(repo: &Path) {
    for finding in aethyme_broker::mcp_config_hygiene::inspect_for_repository(repo) {
        let owner = finding
            .owner
            .as_deref()
            .map(|owner| format!(" ({owner})"))
            .unwrap_or_default();
        eprintln!(
            "warning: MCP server {} in {} [{}]: {} {} {}{owner}",
            finding.server,
            finding.config_file,
            finding.scope,
            finding.field,
            finding.path,
            finding.problem()
        );
        eprintln!(
            "  fix: point the entry at a stable checkout, then restart the agents that loaded it (Codex has no MCP reload)"
        );
    }
}
