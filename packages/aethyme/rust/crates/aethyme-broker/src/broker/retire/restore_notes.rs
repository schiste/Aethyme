//! The last restore on this thread and the next action after a snapshot restore.

use super::*;

/// The restore the last [`Broker::recreate_retired_checkout`] on this
/// thread performed, if any (taken once).
pub(crate) fn take_last_checkout_restore() -> Option<CheckoutRestored> {
    LAST_CHECKOUT_RESTORE.with(|cell| cell.borrow_mut().take())
}

/// The restore the last one on this thread performed, left in place for
/// [`take_last_checkout_restore`] (the reuse command reads it after the
/// parked-checkout restore that made it reported it too).
pub(in super::super) fn peek_last_checkout_restore() -> Option<CheckoutRestored> {
    LAST_CHECKOUT_RESTORE.with(|cell| cell.borrow().clone())
}

/// The next step after restoring a checkout from its snapshot, `None` when
/// nothing needs doing.
#[allow(clippy::too_many_arguments)]
pub(super) fn snapshot_next_action(
    status: &str,
    path: &Path,
    snapshot_ref: &str,
    branch: &str,
    head: Option<&str>,
    base_moved: bool,
    off_branch: bool,
    restored_branch: Option<&str>,
) -> Option<String> {
    let mut steps = Vec::new();
    if !matches!(status, "restored" | "base_moved") {
        steps.push(format!(
            "resolve the conflicts in {}, or inspect the saved state with `git log -p {snapshot_ref}`",
            path.display()
        ));
    }
    if off_branch {
        let place = restored_branch.map_or_else(
            || "detached at the saved HEAD".to_string(),
            |name| format!("on branch {name}"),
        );
        steps.push(format!(
            "the saved commits are not on {branch}; the checkout is {place}: compare with `git log --oneline {branch}..{}` before choosing",
            head.unwrap_or("HEAD")
        ));
    } else if base_moved && let Some(head) = head {
        steps.push(format!(
            "branch {branch} moved past the saved HEAD {head}; to keep the saved state on its own branch run `git switch -c {branch}-restored {head}`"
        ));
    }
    (!steps.is_empty()).then(|| steps.join("; "))
}
