//! Adding a JJ workspace so that starts of one repository run in parallel.
//!
//! Only the registration touches state all agents share, so only that runs
//! under the broker's workspace lock:
//!
//! 1. **Register** (under the lock): add a workspace without files, on JJ's
//!    root commit, from the broker's registrar workspace
//!    ([`crate::jj_registrar`]). Neither is colocated with Git, so JJ takes
//!    no import/export lock and opens no linked worktree. The root commit is
//!    used because JJ may not know the start's base yet: only an import of
//!    all refs would tell it.
//! 2. **Link**: add the Git worktree at the base
//!    ([`crate::jj_workspace_link`]). From here the workspace is colocated.
//! 3. **Write the files** (`jj sparse reset`): JJ imports the worktree's
//!    HEAD, which moves the working copy onto the base, and checks it out.
//!    One import/export under JJ's own lock remains here, instead of three,
//!    two of them inside the broker's lock.
//!
//! Before 2026-12-23 `jj workspace add --colocate` did 1 and 2, with two
//! such exports. It still serves a sparse canonical checkout, whose patterns
//! JJ copies only while it registers, and any repository where step 1 fails.
//!
//! The operation-history trim stays safe between the steps: it abandons
//! nothing within [`crate::jj_op_history::ABANDON_QUIET`] of a new operation,
//! nor while a working copy is locked, and it takes the lock of step 1. The
//! orphan rule keeps the workspace from step 1 on, as its working copy exists.

use std::path::Path;
use std::time::Duration;

use crate::jj_workspace_lock::{Patience, acquire};
use crate::vcs::{run_jj, run_jj_in_canonical_checkout, run_jj_in_canonical_checkout_within};

/// Registering edits only JJ's view; one that takes this long is stuck.
const REGISTER_LIMIT: Duration = Duration::from_secs(120);

/// Add workspace `name` at `destination` on `revision`, a full commit id,
/// waiting at most `wait` behind one holder of the workspace lock.
pub(crate) fn add(
    repository_root: &Path,
    name: &str,
    destination: &str,
    revision: &str,
    wait: Duration,
) -> Result<(), String> {
    // The length of the scan each JJ export makes.
    let registered = std::fs::read_dir(repository_root.join(".git/worktrees"))
        .map_or(0, |entries| entries.count());
    crate::phase_telemetry::attach("jj_registered_worktrees", serde_json::json!(registered));
    // A sparse canonical checkout (or one that cannot say) hands its
    // patterns on.
    let whole = run_jj_in_canonical_checkout(
        repository_root,
        &["--ignore-working-copy", "sparse", "list"],
    )
    .is_ok_and(|patterns| patterns.trim() == ".");
    let workspace = Path::new(destination);
    let lock = {
        let _span = crate::phase_telemetry::span("jj_workspace_lock_wait");
        acquire(repository_root, "workspace add", Patience::PerHolder(wait))?
    };
    let colocated = register(repository_root, name, destination, revision, whole)?;
    // Other starts go on while this one makes its checkout.
    drop(lock);
    if !whole {
        return Ok(());
    }
    let written = if colocated {
        Ok(())
    } else {
        crate::jj_workspace_link::link(repository_root, workspace, revision)
    }
    .and_then(|()| write_files(workspace, revision));
    if written.is_err() {
        // Nothing but JJ wrote there: give the reserved place back, so a
        // failed start leaves no registration behind.
        crate::warn_unrecorded(
            "remove the worktree of a failed start",
            crate::jj_workspace_link::unlink_unedited(repository_root, workspace),
        );
        if let Ok(_lock) = acquire(
            repository_root,
            "workspace forget",
            Patience::Total(REGISTER_LIMIT),
        ) {
            remove_registration(repository_root, name, workspace);
        }
    }
    written
}

/// Step 1, under the workspace lock. `true` when the workspace already has
/// its Git worktree, because `jj workspace add --colocate` made it.
fn register(
    repository_root: &Path,
    name: &str,
    destination: &str,
    revision: &str,
    whole: bool,
) -> Result<bool, String> {
    let _span = crate::phase_telemetry::span("jj_workspace_register");
    let mut args = vec!["workspace", "add", "--name", name];
    if whole {
        let apart = crate::jj_registrar::ensure(repository_root).and_then(|registrar| {
            let mut args = args.clone();
            args.extend(["--no-colocate", destination, "--revision", "root()"]);
            args.extend(["--sparse-patterns", "empty"]);
            run_jj_in_canonical_checkout_within(&registrar, &args, REGISTER_LIMIT)
        });
        let Err(error) = apart else {
            return Ok(false);
        };
        crate::phase_telemetry::add("jj_workspace_register_fallback", Duration::ZERO);
        eprintln!("warning: could not add the JJ workspace apart from Git: {error}");
        crate::jj_registrar::discard(repository_root);
        remove_registration(repository_root, name, Path::new(destination));
        args.extend(["--sparse-patterns", "empty"]);
    }
    args.extend(["--colocate", destination, "--revision", revision]);
    run_jj_in_canonical_checkout(repository_root, &args).map(|_| true)
}

/// Check out the whole tree. Until this returns, Git sees every file as
/// deleted there; on failure the caller rolls the checkout back.
fn write_files(workspace: &Path, revision: &str) -> Result<(), String> {
    let _span = crate::phase_telemetry::span("jj_workspace_materialize");
    run_jj(workspace, &["sparse", "reset"])?;
    let parent = run_jj(
        workspace,
        &[
            "--ignore-working-copy",
            "log",
            "-r",
            "@-",
            "--no-graph",
            "-T",
            "commit_id",
        ],
    )?;
    if parent.trim() == revision {
        Ok(())
    } else {
        Err(format!(
            "the new JJ workspace is on {}, not on its base {revision}",
            parent.trim()
        ))
    }
}

/// Undo a registration that has no Git worktree yet, so the destination is
/// again the empty directory its reservation made: forget the workspace and
/// remove its `.jj`. Leaves everything in place once a `.git` exists.
fn remove_registration(repository_root: &Path, name: &str, workspace: &Path) {
    if std::fs::symlink_metadata(workspace.join(".git")).is_ok() {
        return;
    }
    crate::warn_unrecorded(
        "forget the JJ workspace of a failed start",
        run_jj_in_canonical_checkout(
            &crate::jj_registrar::directory(repository_root),
            &["--ignore-working-copy", "workspace", "forget", "--", name],
        ),
    );
    if let Err(error) = std::fs::remove_dir_all(workspace.join(".jj"))
        && error.kind() != std::io::ErrorKind::NotFound
    {
        crate::warn_unrecorded("remove a failed start's .jj", Err::<(), _>(error));
    }
}
