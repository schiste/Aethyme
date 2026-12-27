//! Give a JJ workspace that has no Git checkout its linked Git worktree.
//!
//! JJ and Git both refuse to create theirs in a directory that is not empty,
//! so the worktree is added inside the workspace's own `.jj`, without files,
//! and its two pointers are then written for the workspace itself. JJ does
//! the same when it colocates an existing workspace, but ends with `git
//! worktree repair`, which reads every other worktree of the repository.

use std::fs;
use std::path::{Path, PathBuf};

/// The worktree is added at `<workspace>/.jj/aethyme-link/<name>`, three
/// levels below the workspace. Git names the registration after `<name>`.
const LINK_DIRECTORY: &str = ".jj/aethyme-link";
const LEVELS: usize = 3;

/// Register `workspace` as a Git worktree detached at `revision`, with that
/// commit's index and no files: what `jj workspace add --colocate` leaves.
pub(crate) fn link(repository_root: &Path, workspace: &Path, revision: &str) -> Result<(), String> {
    let _span = crate::phase_telemetry::span("jj_workspace_git_link");
    let name = workspace
        .file_name()
        .ok_or("the workspace directory has no name")?;
    let parking = workspace.join(LINK_DIRECTORY);
    let temporary = parking.join(name);
    let path = temporary
        .to_str()
        .ok_or("the workspace path is not valid UTF-8")?;
    // JJ writes this file when it adds a colocated workspace: it keeps Git
    // from seeing `.jj`.
    fs::write(workspace.join(".jj/.gitignore"), "/*\n")
        .map_err(|error| format!("could not write .jj/.gitignore: {error}"))?;
    git(
        repository_root,
        &[
            "worktree",
            "add",
            "--no-checkout",
            "--detach",
            path,
            revision,
        ],
    )?;
    move_registration(&temporary, workspace)?;
    for leftover in [temporary.as_path(), parking.as_path()] {
        fs::remove_dir(leftover)
            .map_err(|error| format!("could not remove {}: {error}", leftover.display()))?;
    }
    git(workspace, &["read-tree", "HEAD"]).map(drop)
}

/// Remove the Git worktree of a workspace whose checkout did not finish, if
/// every file it has is unchanged from its commit; otherwise leave it.
pub(crate) fn unlink_unedited(repository_root: &Path, workspace: &Path) -> Result<(), String> {
    let Some(path) = workspace
        .to_str()
        .filter(|_| fs::symlink_metadata(workspace.join(".git")).is_ok())
    else {
        return Ok(());
    };
    let status = git(
        workspace,
        &["status", "--porcelain", "--untracked-files=all"],
    )?;
    if let Some(change) = status.lines().find(|line| !line.starts_with(" D ")) {
        return Err(format!("it has a change ({change}); left in place"));
    }
    git(repository_root, &["worktree", "remove", "--force", path]).map(drop)
}

/// Point the registration made for `temporary` at `workspace`. Git writes
/// both pointers absolute, or relative with `extensions.relativeWorktrees`;
/// the form is kept. The registration names an existing `.git` file
/// throughout, so no concurrent `git worktree prune` takes it for stale.
fn move_registration(temporary: &Path, workspace: &Path) -> Result<(), String> {
    let failed = |what: &Path, error: &dyn std::fmt::Display| {
        format!(
            "could not move the worktree registration {}: {error}",
            what.display()
        )
    };
    let old_link = temporary.join(".git");
    let new_link = workspace.join(".git");
    let text = fs::read_to_string(&old_link).map_err(|error| failed(&old_link, &error))?;
    let target = text
        .strip_prefix("gitdir: ")
        .map(|target| target.trim_end_matches('\n'))
        .ok_or_else(|| failed(&old_link, &"not a Git worktree pointer"))?;
    let admin = if Path::new(target).is_absolute() {
        PathBuf::from(target)
    } else {
        PathBuf::from(
            target
                .strip_prefix(&"../".repeat(LEVELS))
                .ok_or_else(|| failed(&old_link, &"unexpected relative pointer"))?,
        )
    };
    let back = workspace.join(&admin).join("gitdir");
    let recorded = fs::read_to_string(&back).map_err(|error| failed(&back, &error))?;
    let recorded = PathBuf::from(recorded.trim_end_matches('\n'));
    // <workspace>/.jj/aethyme-link/<name>/.git
    let recorded_workspace = recorded
        .ancestors()
        .nth(LEVELS + 1)
        .filter(|_| {
            recorded.ends_with(
                Path::new(LINK_DIRECTORY)
                    .join(temporary.file_name().unwrap_or_default())
                    .join(".git"),
            )
        })
        .ok_or_else(|| failed(&back, &"it names another directory"))?;
    fs::write(&new_link, format!("gitdir: {}\n", admin.display()))
        .map_err(|error| failed(&new_link, &error))?;
    let replacement = back.with_file_name("gitdir.aethyme");
    fs::write(
        &replacement,
        format!("{}\n", recorded_workspace.join(".git").display()),
    )
    .and_then(|()| fs::rename(&replacement, &back))
    .map_err(|error| failed(&back, &error))?;
    fs::remove_file(&old_link).map_err(|error| failed(&old_link, &error))
}

fn git(directory: &Path, args: &[&str]) -> Result<String, String> {
    let mut command = crate::git::git_command();
    command.args(args).current_dir(directory);
    let output =
        crate::bounded_output::output_within(&mut command, std::time::Duration::from_secs(10 * 60))
            .map_err(|error| format!("could not run git {}: {error}", args[0]))?
            .ok_or_else(|| format!("git {} exceeded its time limit", args[0]))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        Err(format!(
            "git {} failed: {}",
            args[..2.min(args.len())].join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}
