//! A JJ workspace of the broker's own, from which it registers and forgets
//! other workspaces.
//!
//! In a workspace that shares its directory with a Git checkout, every JJ
//! command that ends in an operation exports refs, and JJ 0.47 then opens
//! every linked Git worktree of the repository to look at its HEAD
//! (`export_some_refs` in `lib/src/git.rs`), under the lock all other JJ
//! commands need (`.jj/repo/git_import_export.lock`). With 374 worktrees one
//! registration held the broker's workspace lock for minutes. A workspace
//! without a `.git` does neither: JJ takes that lock and exports only for
//! colocated workspaces (`working_copy_shared_with_git`). No option turns
//! the export off, so these commands run from this workspace instead.
//!
//! It has no files, and its working-copy commit is an empty child of JJ's
//! root commit, which nothing rewrites. To the operation-history trim it is
//! a workspace like any other (its directory exists, its recorded operation
//! advances with every use); the orphan rule keeps it because its working
//! copy is present. Only holders of the workspace lock create or discard it.

use std::path::{Path, PathBuf};

use crate::vcs::run_jj_in_canonical_checkout;

/// Its name; a session's slug never contains a dot.
pub(crate) const NAME: &str = "aethyme.registrar";
const DIRECTORY: &str = ".aethyme/run/jj-registrar";

/// Where to run a command that only edits JJ's view: the registrar when this
/// repository has one, otherwise the canonical checkout.
pub(crate) fn directory(repository_root: &Path) -> PathBuf {
    existing(repository_root).unwrap_or_else(|| repository_root.to_path_buf())
}

fn existing(repository_root: &Path) -> Option<PathBuf> {
    let directory = repository_root.join(DIRECTORY);
    let usable = directory.join(".jj/working_copy/checkout").is_file()
        && std::fs::symlink_metadata(directory.join(".git")).is_err();
    usable.then_some(directory)
}

/// The registrar, created on first use. The caller holds the workspace lock.
pub(crate) fn ensure(repository_root: &Path) -> Result<PathBuf, String> {
    if let Some(directory) = existing(repository_root) {
        return Ok(directory);
    }
    let _span = crate::phase_telemetry::span("jj_registrar_create");
    discard(repository_root);
    let directory = repository_root.join(DIRECTORY);
    let destination = directory
        .to_str()
        .ok_or_else(|| "the JJ registrar path is not valid UTF-8".to_string())?;
    run_jj_in_canonical_checkout(
        repository_root,
        &[
            "workspace",
            "add",
            "--name",
            NAME,
            "--no-colocate",
            destination,
            "--revision",
            "root()",
            "--sparse-patterns",
            "empty",
        ],
    )?;
    existing(repository_root).ok_or_else(|| "JJ did not create the registrar workspace".into())
}

/// Drop a registrar that is incomplete or that JJ refuses to work in, so the
/// next [`ensure`] makes a new one. The caller holds the workspace lock.
pub(crate) fn discard(repository_root: &Path) {
    let directory = repository_root.join(DIRECTORY);
    // JJ exits 0, with a warning, for a name it does not know.
    crate::warn_unrecorded(
        "forget the JJ registrar workspace",
        run_jj_in_canonical_checkout(
            repository_root,
            &["--ignore-working-copy", "workspace", "forget", "--", NAME],
        ),
    );
    for result in [
        std::fs::remove_dir_all(directory.join(".jj")),
        std::fs::remove_dir(&directory),
    ] {
        if let Err(error) = result
            && error.kind() != std::io::ErrorKind::NotFound
        {
            crate::warn_unrecorded("remove the JJ registrar workspace", Err::<(), _>(error));
        }
    }
}
