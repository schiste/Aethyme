//! The notices an idle strip leaves in a checkout.

use super::*;

/// Leave the idle strip's notice at `.aethyme/broker-action-required.md` in
/// `worktree`, the file agents are told to read first. It is created only
/// when absent (`create_new`): another notice (a conflict notice) is never
/// overwritten, not even by a check-then-write race. It is never written to
/// a tracked path, and only where the checkout's ignore rules cover it (the
/// notice never shows up in `git status`). When it is not written, the
/// session-scoped blocker and the status advice still carry the command.
pub(crate) fn write_idle_strip_notice(
    worktree: &Path,
    session_id: i64,
    stripped: &[String],
    idle_hours: i64,
) -> NoticeOutcome {
    write_prepare_notice(
        worktree,
        session_id,
        &format!(
            "Session {session_id} had no activity for {idle_hours} hour(s) and no process in this \
             checkout, so its regenerable dependency directories were moved out for deletion:"
        ),
        stripped,
    )
}

/// The same notice after a restore from a recovery archive: regenerable
/// directories are never archived, so the restored checkout lacks them.
pub(crate) fn write_restore_notice(
    worktree: &Path,
    session_id: i64,
    missing: &[String],
) -> NoticeOutcome {
    write_prepare_notice(
        worktree,
        session_id,
        &format!(
            "Session {session_id}'s checkout was restored from its recovery archive. Regenerable \
             dependency directories are never archived, so they are missing:"
        ),
        missing,
    )
}

/// Write the notice that dependencies are missing and one command rebuilds
/// them (see [`write_idle_strip_notice`] for where and when it is written).
fn write_prepare_notice(
    worktree: &Path,
    session_id: i64,
    explanation: &str,
    removed: &[String],
) -> NoticeOutcome {
    let relative = crate::merge::ACTION_REQUIRED_RELPATH;
    let path = worktree.join(relative);
    if path.exists() {
        return if crate::preparation::is_idle_strip_notice(&path) {
            NoticeOutcome::AlreadyPresent
        } else {
            NoticeOutcome::OtherNotice
        };
    }
    // `check-ignore --no-index` calls a tracked-and-ignored path ignored, so
    // the tracked state is asked on its own first.
    if git_succeeds(worktree, &["ls-files", "--error-unmatch", "--", relative]) {
        return NoticeOutcome::Tracked;
    }
    if !git_succeeds(
        worktree,
        &["check-ignore", "-q", "--no-index", "--", relative],
    ) {
        return NoticeOutcome::NotIgnored;
    }
    let body = format!(
        "{}\n# Dependencies were removed from this checkout\n\n{explanation}\n\n{}\n\n\
         Your work is untouched: commits, staged and unstaged changes and every other file are \
         where you left them.\n\n\
         Rebuild the dependencies with one command before building or testing:\n\n    {}\n\n\
         This notice disappears once the session is prepared again.\n",
        crate::preparation::IDLE_STRIP_NOTICE_HEADER,
        removed
            .iter()
            .map(|relative| format!("- `{relative}`"))
            .collect::<Vec<_>>()
            .join("\n"),
        crate::preparation::prepare_command(session_id),
    );
    let created = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| {
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
        });
    match created {
        Ok(mut file) => {
            use std::io::Write as _;
            if file.write_all(body.as_bytes()).is_ok() {
                NoticeOutcome::Written
            } else {
                NoticeOutcome::Failed
            }
        }
        // Someone wrote a notice between the check and the create: theirs
        // stays.
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            NoticeOutcome::OtherNotice
        }
        Err(_) => NoticeOutcome::Failed,
    }
}
