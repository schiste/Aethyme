//! Moving the branch and working tree one step.

use super::*;

pub(super) fn first_line(error: &crate::GitError) -> String {
    error
        .to_string()
        .lines()
        .next()
        .unwrap_or("")
        .chars()
        .take(300)
        .collect()
}

/// Move the primary checkout one step, `from` to `to`, journaled: marker,
/// tree and index first, branch ref last (compare-and-swap). If the swap
/// loses, HEAD is re-read: at the target the move is done; unmoved, the swap
/// is retried once and otherwise the tree goes back by the same two-tree
/// merge; anywhere else the tree is left alone and the marker kept.
/// `between` runs after the tree update; returning false stops there, as a
/// killed process would (tests).
#[cfg(test)]
pub(crate) fn move_step(
    checkout: &GitRepo,
    main_root: &Path,
    branch: &str,
    from: &str,
    to: &str,
    between: &mut dyn FnMut() -> bool,
) -> StepResult {
    move_step_replacing(checkout, main_root, branch, from, to, &[], between)
}

/// [`move_step`], first putting each proven-generated file in `replace` back
/// to its committed content (after a backup), so Git's two-tree merge can
/// update it like any clean file. Each file's bytes are re-checked against
/// the proven blob immediately before; a change since the proof stops the
/// step with nothing replaced.
pub(crate) fn move_step_replacing(
    checkout: &GitRepo,
    main_root: &Path,
    branch: &str,
    from: &str,
    to: &str,
    replace: &[Replacement],
    between: &mut dyn FnMut() -> bool,
) -> StepResult {
    let marker = MoveMarker {
        schema_version: 1,
        branch: branch.to_string(),
        from: from.to_string(),
        to: to.to_string(),
        started_at: crate::clock::epoch_ms(),
        pid: std::process::id(),
    };
    match write_marker_new(main_root, &marker) {
        Ok(true) => {}
        Ok(false) => {
            return StepResult::Refused("another main-checkout move holds its marker".into());
        }
        Err(error) => {
            return StepResult::Refused(format!("could not write the move marker: {error}"));
        }
    }
    if checkout.head_commit().ok().as_deref() != Some(from) {
        clear_marker(main_root);
        return StepResult::Refused("HEAD moved before the update".into());
    }
    let backup = if replace.is_empty() {
        None
    } else {
        match replace_generated_files(checkout, main_root, replace) {
            Ok(backup) => Some(backup),
            Err(message) => {
                clear_marker(main_root);
                return StepResult::Refused(message);
            }
        }
    };
    let put_back = |checkout: &GitRepo| {
        backup
            .as_deref()
            .map(|backup| restore_generated_files(checkout, main_root, from, replace, backup))
            .unwrap_or_default()
    };
    if let Err(error) = checkout.update_tree_preserving_local_changes(from, to, MOVE_BUDGET) {
        // Git refuses before writing; prove that before dropping the marker,
        // since a killed or failed write could have stopped half way.
        return match classify_tree(checkout, main_root, from, to) {
            Ok(TreeState::AtFrom) => {
                let note = put_back(checkout);
                clear_marker(main_root);
                StepResult::Refused(format!("{}{note}", first_line(&error)))
            }
            _ => {
                // Files the replacement wrote and nothing changed since are
                // still safe to put back; the rest stays for a person.
                let note = put_back(checkout);
                StepResult::Unresolved(format!(
                    "the tree update failed part way and the checkout could not be proven unchanged: {}{note}",
                    first_line(&error)
                ))
            }
        };
    }
    if !between() {
        return StepResult::Interrupted;
    }
    match checkout.swap_branch_ref(branch, from, to, MOVE_BUDGET) {
        Ok(()) => {
            clear_marker(main_root);
            StepResult::Moved
        }
        // The swap lost: act on where HEAD actually is, never on where it
        // was expected to be.
        Err(swap) => match checkout.head_commit() {
            // Another writer (a person's pull, say) took HEAD to the same
            // target: the tree is already right for it.
            Ok(head) if head == to => {
                clear_marker(main_root);
                StepResult::Moved
            }
            // HEAD did not move (a transient ref lock): retry the swap once,
            // then move the tree back to match HEAD.
            Ok(head) if head == from => {
                if checkout
                    .swap_branch_ref(branch, from, to, MOVE_BUDGET)
                    .is_ok()
                {
                    clear_marker(main_root);
                    return StepResult::Moved;
                }
                match checkout.update_tree_preserving_local_changes(to, from, MOVE_BUDGET) {
                    Ok(()) => {
                        let note = put_back(checkout);
                        clear_marker(main_root);
                        StepResult::Refused(format!(
                            "the branch ref could not be moved, so the tree was moved back: {}{note}",
                            first_line(&swap)
                        ))
                    }
                    Err(error) => StepResult::Unresolved(format!(
                        "the branch ref could not be moved and the tree could not be moved back: {}",
                        first_line(&error)
                    )),
                }
            }
            // Anywhere else (another commit, or past the target): the tree
            // matches neither HEAD nor its start provably. Leave it and the
            // marker for a person.
            Ok(head) => StepResult::Unresolved(format!(
                "HEAD moved to {head} during the update, which is neither the move's start {from} nor its target {to}; the tree was left as the update wrote it"
            )),
            Err(error) => StepResult::Unresolved(format!(
                "the branch ref swap failed and HEAD could not be read: {}",
                first_line(&error)
            )),
        },
    }
}
