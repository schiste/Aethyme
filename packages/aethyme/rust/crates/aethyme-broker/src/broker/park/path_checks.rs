//! Path comparison, per-worktree state and the cause of an unexamined verdict.

use super::*;

/// Whether two paths name one folder (equal, or equal parents by their
/// resolved form and equal names: the folder itself may be missing).
pub(super) fn same_path(known: &Path, path: &Path) -> bool {
    if known == path {
        return true;
    }
    match (
        known.parent(),
        path.parent(),
        known.file_name(),
        path.file_name(),
    ) {
        (Some(known_parent), Some(parent), Some(known_name), Some(name)) => {
            known_name == name
                && matches!(
                    (known_parent.canonicalize(), parent.canonicalize()),
                    (Ok(left), Ok(right)) if left == right
                )
        }
        _ => false,
    }
}

/// Whether the checkout holds Git state of its own that the move into the
/// trash would drop: a per-worktree config, per-worktree refs, or submodule
/// Git directories. An unreadable Git directory counts as state.
pub(super) fn has_per_worktree_state(worktree: &Path) -> bool {
    let Ok(Some(git_dir)) = crate::git::checked_worktree_git_dir(worktree) else {
        return true;
    };
    let non_empty = |relative: &str| {
        std::fs::read_dir(git_dir.join(relative)).is_ok_and(|mut entries| entries.next().is_some())
    };
    git_dir.join("config.worktree").exists() || non_empty("refs/worktree") || non_empty("modules")
}

/// `NotExamined`, remembering which `step` failed and why. The steps are
/// fixed names (never a path or an id) so the attachment stays bounded.
pub(super) fn not_examined<E: std::fmt::Display + ?Sized>(
    step: &'static str,
    error: &E,
) -> ParkRefusal {
    NOT_EXAMINED_CAUSE.with(|cause| {
        *cause.borrow_mut() = Some((step, bounded_cause(&error.to_string())));
    });
    ParkRefusal::NotExamined
}

/// A cause bounded for an attachment.
pub(super) fn bounded_cause(text: &str) -> String {
    text.chars().take(240).collect()
}
