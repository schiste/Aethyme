//! What the disk says about one registration and the folder it names.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use super::Dead;
use crate::jj_orphan_workspaces::{volume_root, volume_root_mounted};

/// Files and folders in a registration that mean an operation is unfinished.
const OPERATION_STATE: [&str; 8] = [
    "MERGE_HEAD",
    "MERGE_AUTOSTASH",
    "CHERRY_PICK_HEAD",
    "REVERT_HEAD",
    "BISECT_LOG",
    "rebase-merge",
    "rebase-apply",
    "sequencer",
];

/// Whether `folder` is proven gone: nothing is at the path, on a volume that
/// is there to say so. A link above it that leads nowhere reads as a volume
/// that is not mounted.
pub(super) fn proven_gone(folder: &Path) -> Result<(), &'static str> {
    if !folder.is_absolute() {
        return Err("relative_path");
    }
    if !volume_root_mounted(&volume_root(folder)) {
        return Err("volume_unmounted");
    }
    match std::fs::symlink_metadata(folder) {
        Ok(_) => return Err("folder_present"),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(_) => return Err("folder_unreadable"),
    }
    for above in folder.ancestors().skip(1) {
        match std::fs::symlink_metadata(above) {
            Ok(_) if above.is_dir() => return Ok(()),
            Ok(_) => return Err("volume_unmounted"),
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(_) => return Err("folder_unreadable"),
        }
    }
    Err("folder_unreadable")
}

/// Every registration under `common_dir`: the folder its `gitdir` file
/// names, and its own directory. One without a readable `gitdir` is left out.
pub(super) fn registrations(common_dir: &Path) -> std::io::Result<Vec<(PathBuf, PathBuf)>> {
    use std::os::unix::ffi::OsStrExt as _;
    let mut found = Vec::new();
    let entries = match std::fs::read_dir(common_dir.join("worktrees")) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(found),
        Err(error) => return Err(error),
    };
    for entry in entries {
        let entry = entry?;
        // Not through a link: only a real directory here is a registration.
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let registration = entry.path();
        let Ok(bytes) = std::fs::read(registration.join("gitdir")) else {
            continue;
        };
        let named = Path::new(std::ffi::OsStr::from_bytes(bytes.trim_ascii_end()));
        let Some(folder) = named.parent().filter(|_| named.ends_with(".git")) else {
            continue;
        };
        let folder = if folder.is_absolute() {
            folder.to_path_buf()
        } else {
            // A relative one is resolved as far as its parent still exists.
            let joined = registration.join(folder);
            match (
                joined
                    .parent()
                    .and_then(|parent| parent.canonicalize().ok()),
                joined.file_name(),
            ) {
                (Some(parent), Some(name)) => parent.join(name),
                _ => continue,
            }
        };
        found.push((folder, registration));
    }
    Ok(found)
}

/// When anything in `registration` last changed; `None` when that cannot be
/// read.
pub(super) fn newest_change(registration: &Path) -> Option<SystemTime> {
    let mut newest = std::fs::symlink_metadata(registration)
        .and_then(|metadata| metadata.modified())
        .ok()?;
    for file in ["gitdir", "HEAD", "index", "ORIG_HEAD", "logs/HEAD"] {
        match std::fs::symlink_metadata(registration.join(file))
            .and_then(|metadata| metadata.modified())
        {
            Ok(changed) => newest = newest.max(changed),
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(_) => return None,
        }
    }
    Some(newest)
}

/// Whether the registration holds state nothing else does: an unfinished
/// operation, or staged content that differs from its commit.
pub(super) fn holds_state(
    main_root: &Path,
    dead: &Dead,
    budget: Duration,
) -> Result<(), &'static str> {
    if OPERATION_STATE.iter().any(|name| {
        !matches!(
            std::fs::symlink_metadata(dead.registration.join(name)),
            Err(error) if error.kind() == ErrorKind::NotFound
        )
    }) {
        return Err("operation_in_progress");
    }
    if !dead.registration.join("index").exists() {
        return Ok(());
    }
    let head = dead
        .head
        .as_deref()
        .filter(|head| head.bytes().any(|byte| byte != b'0'))
        .ok_or("head_unresolved")?;
    let git_dir = format!(
        "--git-dir={}",
        dead.registration
            .to_str()
            .ok_or("registration_unreadable")?
    );
    match crate::ref_backlog::run_git(
        main_root,
        &[
            &git_dir,
            "diff-index",
            "--cached",
            "--name-only",
            head,
            "--",
        ],
        None,
        budget,
    ) {
        Ok(output) if output.stdout.is_empty() => Ok(()),
        Ok(_) => Err("staged_changes"),
        Err(_) => Err("staged_changes_unknown"),
    }
}
