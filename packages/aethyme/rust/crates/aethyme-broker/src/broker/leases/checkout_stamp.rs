//! A cheap stamp of a checkout used to tell whether it changed.

use super::*;

impl AbandonmentCheckoutStamp {
    pub(super) fn complete(&self) -> bool {
        !self.unreadable
    }
}

/// A file's text: `Ok(None)` when it does not exist, `Err` when it exists
/// but cannot be read.
pub(super) fn read_optional(path: &std::path::Path) -> Result<Option<String>, ()> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(()),
    }
}

pub(super) fn abandonment_checkout_stamp(
    session: &crate::types::Session,
) -> AbandonmentCheckoutStamp {
    let _span = crate::phase_telemetry::span("abandoned_close_checkout_stamp");
    let worktree = std::path::Path::new(&session.worktree_path);
    let mut stamp = AbandonmentCheckoutStamp {
        head: None,
        branch_tip: None,
        index: None,
        unreadable: false,
    };
    let (git_dir, common_dir) = match checkout_git_dirs(worktree) {
        Ok(Some(dirs)) => dirs,
        Ok(None) => return stamp,
        Err(()) => {
            stamp.unreadable = true;
            return stamp;
        }
    };
    let head = read_head_commit(&git_dir, &common_dir);
    let tip = read_ref_commit(&common_dir, &format!("refs/heads/{}", session.branch));
    let index = index_identity(&git_dir);
    stamp.unreadable = head.is_err() || tip.is_err() || index.is_err();
    stamp.head = head.ok().flatten();
    stamp.branch_tip = tip.ok().flatten();
    stamp.index = index.ok().flatten();
    stamp
}

/// A checkout's own Git directory and the repository's common directory,
/// through its `.git` entry: a directory (both the same), or a linked
/// worktree's `gitdir:` file whose directory names the common one in its
/// `commondir` file. `Ok(None)` when the checkout has no `.git` entry.
pub(super) fn checkout_git_dirs(
    worktree: &std::path::Path,
) -> Result<Option<(std::path::PathBuf, std::path::PathBuf)>, ()> {
    let dot_git = worktree.join(".git");
    let metadata = match std::fs::symlink_metadata(&dot_git) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
    };
    if metadata.is_dir() {
        return Ok(Some((dot_git.clone(), dot_git)));
    }
    let text = read_optional(&dot_git)?.ok_or(())?;
    let target = std::path::PathBuf::from(text.trim().strip_prefix("gitdir:").ok_or(())?.trim());
    let git_dir = if target.is_absolute() {
        target
    } else {
        worktree.join(target)
    };
    let common_dir = match read_optional(&git_dir.join("commondir"))? {
        Some(text) => {
            let common = std::path::PathBuf::from(text.trim());
            if common.is_absolute() {
                common
            } else {
                git_dir.join(common)
            }
        }
        None => git_dir.clone(),
    };
    Ok(Some((git_dir, common_dir)))
}
