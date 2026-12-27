//! Fingerprints and the console revision.

use super::*;

/// Opaque digest of a worktree path, matching how gates and preparation
/// fingerprint a checkout. Absolute paths are never persisted host-side.
pub fn worktree_fingerprint(worktree_root: &Path) -> String {
    format!(
        "{:x}",
        Sha256::digest(worktree_root.to_string_lossy().as_bytes())
    )
}

/// Short, human-facing form of a fingerprint, for namespaces and status output.
pub(super) fn short_fingerprint(fingerprint: &str) -> String {
    fingerprint.chars().take(12).collect()
}

/// Exact source identity for a checkout, including its local integration drift.
pub fn console_revision(repo: &GitRepo) -> Result<ConsoleRevision, GitError> {
    let branch = repo.current_branch()?;
    let commit = repo.head_commit()?;
    let dirty = repo.is_dirty()?;
    let integration_head = repo.resolve_ref(CONSOLE_INTEGRATION_REF);
    let (integration_relation, ahead_commits, behind_commits) =
        if let Some(integration_head) = integration_head.as_deref() {
            let ahead_commits = repo.commit_count_between(integration_head, &commit)?;
            let behind_commits = repo.commit_count_between(&commit, integration_head)?;
            let relation = match (ahead_commits, behind_commits) {
                (0, 0) => ConsoleIntegrationRelation::Current,
                (0, _) => ConsoleIntegrationRelation::Behind,
                (_, 0) => ConsoleIntegrationRelation::Ahead,
                _ => ConsoleIntegrationRelation::Diverged,
            };
            (relation, ahead_commits, behind_commits)
        } else {
            (ConsoleIntegrationRelation::Unavailable, 0, 0)
        };
    Ok(ConsoleRevision {
        branch,
        commit,
        dirty,
        integration_branch: CONSOLE_INTEGRATION_REF.into(),
        integration_head,
        integration_relation,
        ahead_commits,
        behind_commits,
    })
}
