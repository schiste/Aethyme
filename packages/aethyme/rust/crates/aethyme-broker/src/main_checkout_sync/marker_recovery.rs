//! Recovering from an interrupted move, which may move the branch.

use super::*;

/// Where the index and working tree stand on the paths a `from`→`to` move
/// changes. Paths the move does not change are local work either way.
pub(crate) fn classify_tree(
    checkout: &GitRepo,
    main_root: &Path,
    from: &str,
    to: &str,
) -> Result<TreeState, crate::GitError> {
    let changes = checkout.changed_between_with_status(from, to)?;
    let index_vs_to = checkout.index_paths_differing_from(to)?;
    let index_vs_from = checkout.index_paths_differing_from(from)?;
    let worktree = checkout.worktree_paths_differing_from_index()?;
    let on_disk = |path: &str| main_root.join(path).symlink_metadata().is_ok();
    let at_to = changes.iter().all(|(status, path)| {
        !index_vs_to.contains(path)
            && !worktree.contains(path)
            && (*status != b'D' || !on_disk(path))
    });
    if at_to {
        return Ok(TreeState::AtTo);
    }
    let at_from = changes.iter().all(|(status, path)| {
        !index_vs_from.contains(path)
            && !worktree.contains(path)
            && (*status != b'A' || !on_disk(path))
    });
    Ok(if at_from {
        TreeState::AtFrom
    } else {
        TreeState::Partial
    })
}

/// Resolve an interrupted move by the same non-destructive means: finish it
/// (the tree is provably at `to`: swap the ref) or drop it (the tree is
/// provably at `from`). Anything else stays as found.
pub(crate) fn resolve_marker(
    checkout: &GitRepo,
    main_root: &Path,
    marker: &MoveMarker,
) -> Recovery {
    if let Ok(Some(operation)) = checkout.in_progress_operation() {
        return Recovery::Hold(SyncReason::OperationInProgress, operation.to_string());
    }
    let now = crate::clock::epoch_ms();
    if marker.pid != std::process::id()
        && crate::broker::pid_alive(i64::from(marker.pid))
        && now.saturating_sub(marker.started_at) < MARKER_LIVE_MS
    {
        return Recovery::Hold(
            SyncReason::OperationInProgress,
            format!(
                "another main-checkout move (pid {}) is in progress",
                marker.pid
            ),
        );
    }
    let branch = checkout.current_branch().unwrap_or_default();
    if branch != marker.branch {
        return Recovery::Hold(
            SyncReason::Interrupted,
            format!(
                "an interrupted move of {} was found while the checkout is on {branch}",
                marker.branch
            ),
        );
    }
    let head = checkout.head_commit().unwrap_or_default();
    if head == marker.to {
        // The ref moves only after the tree, so the move completed.
        clear_marker(main_root);
        return Recovery::Cleared("finished");
    }
    if head != marker.from {
        return Recovery::Hold(
            SyncReason::Interrupted,
            format!(
                "an interrupted move from {} to {} was found with HEAD at {head}",
                marker.from, marker.to
            ),
        );
    }
    match classify_tree(checkout, main_root, &marker.from, &marker.to) {
        Ok(TreeState::AtTo) => {
            match checkout.swap_branch_ref(&marker.branch, &marker.from, &marker.to, MOVE_BUDGET) {
                Ok(()) => {
                    clear_marker(main_root);
                    Recovery::Cleared("finished")
                }
                Err(error) => Recovery::Hold(
                    SyncReason::Interrupted,
                    format!(
                        "the interrupted move's tree is complete but its ref could not be moved: {}",
                        first_line(&error)
                    ),
                ),
            }
        }
        Ok(TreeState::AtFrom) => {
            clear_marker(main_root);
            Recovery::Cleared("rolled_back")
        }
        Ok(TreeState::Partial) => Recovery::Hold(
            SyncReason::Interrupted,
            format!(
                "an interrupted move from {} to {} left some of its paths updated and others not",
                marker.from, marker.to
            ),
        ),
        Err(error) => Recovery::Hold(
            SyncReason::InspectionFailed,
            format!(
                "could not inspect an interrupted move: {}",
                first_line(&error)
            ),
        ),
    }
}
