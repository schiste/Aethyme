//! What a checkout's Git directory says.

use super::*;

/// Run one bounded Git query in `worktree`; whether it exited 0.
pub(super) fn git_succeeds(worktree: &Path, args: &[&str]) -> bool {
    let mut command = crate::git::git_command();
    command.args(args).current_dir(worktree);
    crate::bounded_output::output_limited(&mut command, crate::git::git_timeout(), 4096).is_ok_and(
        |output| {
            matches!(output, crate::bounded_output::LimitedOutput::Completed(output) if output.status.success())
        },
    )
}

/// The Git administrative directory of `worktree`: `.git` itself, or the
/// directory a linked worktree's `.git` file points to.
pub(super) fn git_admin_dir(worktree: &Path) -> Option<PathBuf> {
    let dot_git = worktree.join(".git");
    let metadata = std::fs::symlink_metadata(&dot_git).ok()?;
    if metadata.is_dir() {
        return Some(dot_git);
    }
    let text = std::fs::read_to_string(&dot_git).ok()?;
    let target = Path::new(text.lines().next()?.strip_prefix("gitdir:")?.trim());
    Some(if target.is_absolute() {
        target.to_path_buf()
    } else {
        worktree.join(target)
    })
}

/// Activity on the directories the strip would remove, which the changed-file
/// probe cannot see (it ignores gitignored paths): a recent modification time
/// on a covered candidate's root, or on the file its install or environment
/// creation writes last (`.modules.yaml`, `.package-lock.json`,
/// `pyvenv.cfg`). A fresh `npm install` or a new virtual environment counts.
pub(super) fn recent_regenerable_root(
    worktree: &Path,
    covered: &[super::super::strip::StripCandidate],
    since: std::time::SystemTime,
) -> bool {
    let newer = |path: &Path| {
        std::fs::metadata(path)
            .and_then(|metadata| metadata.modified())
            .is_ok_and(|modified| modified >= since)
    };
    covered.iter().any(|candidate| {
        let root = worktree.join(&candidate.relative);
        newer(&root)
            || [".modules.yaml", ".package-lock.json", "pyvenv.cfg"]
                .iter()
                .any(|marker| newer(&root.join(marker)))
    })
}
