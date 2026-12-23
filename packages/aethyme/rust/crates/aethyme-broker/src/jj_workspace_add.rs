//! Adding a JJ workspace in two steps, so checkouts are written in parallel.
//!
//! `jj workspace add` writes every file while it holds the repository's Git
//! import/export lock, and the broker held its own workspace lock around it.
//! On a large repository each start therefore blocked every other start, and
//! every JJ command of every other agent, for the whole checkout. Only the
//! registration touches shared state: it runs under the lock with no files,
//! and the files are written afterwards under the new workspace's own lock.
//!
//! The operation-history trim stays safe between the two steps: it does not
//! abandon anything within [`crate::jj_op_history::ABANDON_QUIET`] of a new
//! operation, nor while a working copy is locked.

use std::path::Path;

use crate::vcs::{run_jj, run_jj_in_canonical_checkout};

/// What a new workspace checks out when it is registered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Files {
    /// None yet: [`write_files`] checks out the whole tree.
    Later,
    /// The canonical checkout's own sparse patterns, at once: JJ copies them
    /// only while it registers the workspace.
    Inherited,
}

/// How to add a workspace of `repository_root`: in two steps unless the
/// canonical checkout is sparse (or cannot say).
pub(crate) fn plan(repository_root: &Path) -> Files {
    match run_jj_in_canonical_checkout(
        repository_root,
        &["--ignore-working-copy", "sparse", "list"],
    ) {
        Ok(patterns) if patterns.trim() == "." => Files::Later,
        _ => Files::Inherited,
    }
}

/// Register the workspace. The caller holds the workspace lock.
pub(crate) fn register(
    repository_root: &Path,
    name: &str,
    destination: &str,
    revision: &str,
    files: Files,
) -> Result<(), String> {
    let _span = crate::phase_telemetry::span("jj_workspace_register");
    let mut args = vec![
        "workspace",
        "add",
        "--name",
        name,
        "--colocate",
        destination,
        "--revision",
        revision,
    ];
    if files == Files::Later {
        args.extend(["--sparse-patterns", "empty"]);
    }
    run_jj_in_canonical_checkout(repository_root, &args).map(drop)
}

/// Write every file of a workspace registered with [`Files::Later`]. Needs
/// no broker lock. On failure the caller rolls the checkout back, as it does
/// when the registration fails: until this returns, Git sees every file as
/// deleted there.
pub(crate) fn write_files(workspace: &Path) -> Result<(), String> {
    let _span = crate::phase_telemetry::span("jj_workspace_materialize");
    run_jj(workspace, &["sparse", "reset"]).map(drop)
}
