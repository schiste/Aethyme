//! The base a worktree's changes are compared with.

use super::{git, name_status_paths};
use std::path::Path;

/// The base a session diff is measured from: the merge base with the local
/// integration branch, else with the remote default branch, else nothing.
pub fn diff_base(worktree: &Path) -> Option<String> {
    for candidate in [
        "aethyme/integration",
        "origin/HEAD",
        "origin/main",
        "origin/master",
    ] {
        if let Ok(base) = git(worktree, &["merge-base", "HEAD", candidate]) {
            let base = base.trim();
            if !base.is_empty() {
                return Some(base.to_string());
            }
        }
    }
    None
}

/// The base a broker-managed session is measured from: its recorded
/// `diff_base`, which `broker sync`, repair rebases and `start --reuse` move
/// forward, else the immutable checkout HEAD recorded at creation. Reading
/// only the creation HEAD would count every default-branch commit a sync
/// merged in as the session's own change (#1400).
fn session_base(worktree: &Path) -> Result<Option<String>, String> {
    let checkout = crate::GitRepo::discover(worktree).map_err(|e| e.to_string())?;
    let main = checkout.main_root().map_err(|e| e.to_string())?;
    let database = crate::broker_db_path(&main).map_err(|e| e.to_string())?;
    if !database.exists() {
        return Ok(None);
    }
    let store = crate::BrokerStore::open_in_repo(&main).map_err(|e| e.to_string())?;
    let session = store
        .session_for_worktree(&checkout.root().to_string_lossy())
        .map_err(|e| e.to_string())?;
    match session {
        Some(session) => session
            .diff_base
            .or(session.adopted_head)
            .map(Some)
            .ok_or_else(|| format!("session {} has no recorded base commit", session.id)),
        None => Ok(None),
    }
}

/// Every path the session changed: committed and uncommitted changes
/// against the base (both sides of renames) plus untracked files. Without a
/// base (no integration branch or remote default branch), only uncommitted
/// changes against `HEAD` count; the caller warns, since committed changes
/// are then invisible.
pub fn changed_paths(worktree: &Path) -> Result<(Option<String>, Vec<String>), String> {
    let base = match session_base(worktree)? {
        Some(base) => Some(base),
        None => diff_base(worktree),
    };
    let against = match &base {
        Some(base) => Some(base.as_str()),
        None => git(worktree, &["rev-parse", "--verify", "-q", "HEAD"])
            .ok()
            .map(|_| "HEAD"),
    };
    let mut paths = match against {
        Some(against) => name_status_paths(&git(
            worktree,
            &["diff", "--name-status", "-z", "-M", against],
        )?),
        None => Vec::new(),
    };
    paths.extend(
        git(
            worktree,
            &["ls-files", "-z", "--others", "--exclude-standard"],
        )?
        .split('\0')
        .filter(|l| !l.is_empty())
        .map(str::to_string),
    );
    paths.sort();
    paths.dedup();
    Ok((base, paths))
}
