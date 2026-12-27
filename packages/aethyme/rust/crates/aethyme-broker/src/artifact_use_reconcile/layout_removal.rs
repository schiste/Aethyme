//! Removing the marker layout of a checkout that was removed.

use super::*;

/// Remove the layout of a checkout whose removal just succeeded, when its
/// marker directory is empty. Takes no lock it would wait for: a held lock
/// leaves the layout to the next sweep. The caller has released its own
/// artifact-use reclaimer first (a held lock is this function's refusal).
pub(crate) fn release_layout_of_removed_checkout(main_root: &Path, worktree: &Path) {
    let _span = crate::phase_telemetry::span("artifact_use_layout_release");
    match remove_layout_of_gone_checkout(main_root, worktree) {
        Ok(true) => {
            crate::phase_telemetry::add("artifact_use_layout_removed_at_retirement", Duration::ZERO)
        }
        Ok(false) => {}
        Err(_) => crate::phase_telemetry::add("artifact_use_layout_release_failed", Duration::ZERO),
    }
}
