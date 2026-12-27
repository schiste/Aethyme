//! The reason text of an open-file hold.

use super::*;

pub(super) fn open_file_use_for_worktree<'a>(
    worktree: &Path,
    open_files: &'a [OpenFileUse],
) -> Option<&'a OpenFileUse> {
    let canonical = std::fs::canonicalize(worktree).ok();
    open_files.iter().find(|open| {
        open.path.starts_with(worktree)
            || canonical
                .as_ref()
                .is_some_and(|canonical| open.path.starts_with(canonical))
    })
}

pub(super) fn incomplete_open_file_reason(reason: &str, observed: Option<&OpenFileUse>) -> String {
    let reason = bounded_reason(reason, 240);
    if let Some(open) = observed {
        bounded_reason(
            &format!(
                "{}; lsof snapshot incomplete ({reason}); kept for safety",
                open_file_use_reason(open)
            ),
            520,
        )
    } else {
        format!("process use could not be checked ({reason}); kept for safety")
    }
}

pub(crate) fn open_file_use_reason(open: &OpenFileUse) -> String {
    format!(
        "process {} ({}) has {} open",
        open.pid,
        bounded_process_command(&open.command),
        bounded_open_path(&open.path)
    )
}
