//! Refreshing a project's workdir to a revision, at the start of a session.
//!
//! Mechanism: `git archive <head>` into a scratch directory, then
//! [`super::tree_sync::sync`] mirrors it onto the workdir. Only files outside
//! `.code-proof/` are written or removed, so a human edit of `Props/`,
//! `pinned/`, `DECISIONS.md` or any other state file cannot be clobbered; the
//! agent's own `.code-proof/` work survives for the same reason. The workdir
//! is not a Git checkout (a worktree's checkout would have to be trusted not
//! to overwrite a tracked `.code-proof/`), so the lane's own commit scripts
//! see no repository: its drafts need no `.git/info/exclude` entry.

use std::path::Path;

use serde::Serialize;

use super::lane::ProjectLane;
use super::project_dir::{Sidecar, load_sidecar, save_sidecar, workdir};

#[derive(Debug, Clone, Serialize)]
pub struct RefreshReport {
    pub head: String,
    /// The workdir did not exist before this refresh.
    pub created: bool,
    /// The sidecar already named this revision: nothing was exported.
    pub up_to_date: bool,
    pub files_written: usize,
    pub files_removed: usize,
}

/// `requested` or, by default, the fetched remote default branch
/// (`origin/HEAD`, else the tracking upstream), then `origin/main`, then
/// `HEAD`, as a full revision. `aethyme/integration` is not a default: in a
/// verify-only repository it never moves (it was 1246 commits behind main
/// here), so a project refreshed to it would prove stale code.
pub fn resolve_head(checkout: &Path, requested: Option<&str>) -> Result<String, String> {
    let repo = crate::GitRepo::discover(checkout)
        .map_err(|error| format!("not inside a Git checkout: {error}"))?;
    if requested.is_none()
        && let Some((_, commit)) = repo.upstream_default()
    {
        return Ok(commit);
    }
    let candidates: Vec<&str> = requested
        .map(|rev| vec![rev])
        .unwrap_or_else(|| vec!["origin/main", "HEAD"]);
    candidates
        .iter()
        .find_map(|rev| repo.resolve_ref(rev))
        .ok_or_else(|| format!("cannot resolve the project head from {candidates:?}"))
}

/// Make `<main>/.aethyme/proof-projects/` ignored by Git without touching any
/// tracked ignore file: a `.gitignore` of `*` ignores its own directory.
fn ensure_ignored(main_root: &Path) -> std::io::Result<()> {
    let root = main_root.join(super::project_dir::PROJECTS_DIR);
    std::fs::create_dir_all(&root)?;
    let ignore = root.join(".gitignore");
    if ignore.exists() {
        return Ok(());
    }
    std::fs::write(ignore, "*\n")
}

/// Refresh the workdir of `name` to `head`; see the module documentation.
pub fn refresh(
    main_root: &Path,
    checkout: &Path,
    head: &str,
    (lane, name): (ProjectLane, &str),
    scratch: &Path,
) -> Result<RefreshReport, String> {
    let _span = crate::phase_telemetry::span("proof_project_refresh");
    let dir = workdir(main_root, lane, name);
    let created = !dir.is_dir();
    let mut sidecar = load_sidecar(main_root, lane, name);
    let mut report = RefreshReport {
        head: head.to_string(),
        created,
        up_to_date: !created && sidecar.head.as_deref() == Some(head),
        files_written: 0,
        files_removed: 0,
    };
    if report.up_to_date {
        return Ok(report);
    }
    let fail = |what: &str, error: std::io::Error| format!("cannot {what}: {error}");
    ensure_ignored(main_root).map_err(|error| fail("create the projects directory", error))?;
    std::fs::create_dir_all(&dir).map_err(|error| fail("create the workdir", error))?;
    let exported = super::export::export_head(checkout, head, scratch)?;
    let synced = super::tree_sync::sync(&exported, &dir, &sidecar.files);
    super::reap::remove_tree(&exported, "project export");
    let (files, written, removed) = synced.map_err(|error| fail("refresh the workdir", error))?;
    report.files_written = written;
    report.files_removed = removed;
    sidecar = Sidecar {
        head: Some(head.to_string()),
        files,
        ..sidecar
    };
    save_sidecar(main_root, lane, name, &sidecar)
        .map_err(|error| fail("record the refresh", error))?;
    Ok(report)
}
