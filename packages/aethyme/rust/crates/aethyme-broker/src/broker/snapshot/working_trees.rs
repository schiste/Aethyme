//! The trees that make up a working state.

use super::*;

/// What `working_state_of` measured: the checkout's real-index tree (`None`
/// for an unmerged index, which has no tree) and the full `working_tree_hash`.
pub(super) struct WorkingState {
    pub(super) index_tree: Option<String>,
    /// `ls-files --stage -z` of the copy before it is refreshed: what an
    /// unmerged index is compared by.
    pub(super) stage: Vec<u8>,
    pub(super) full_tree: String,
}

/// Refresh `index` with `add -u`, hand the tracked tree to `with_tracked`
/// (the snapshot commits it as W), then add the untracked files and return
/// `(with_tracked's value, full tree)`. The single definition of the
/// `working_tree_hash`.
pub(super) fn working_state_trees<T>(
    ctx: &Ctx<'_>,
    index: &Path,
    pathspecs: &[u8],
    with_tracked: impl FnOnce(&str) -> Result<T, SnapshotError>,
) -> Result<(T, String), SnapshotError> {
    {
        let _span = crate::phase_telemetry::span("checkout_snapshot_hash_refresh");
        // With nothing tracked there is nothing to update, and `add -u -- .`
        // then exits 128 (pathspec '.' did not match any file known to git).
        let tracked = ctx.bytes(&["ls-files", "-z"], Some(index), None, true)?;
        if !tracked.is_empty() {
            ctx.bytes(&["add", "-u", "--", "."], Some(index), None, true)?;
        }
    }
    let tracked_tree = ctx.text(&["write-tree"], Some(index))?;
    let value = with_tracked(&tracked_tree)?;
    let full = if pathspecs.is_empty() {
        tracked_tree
    } else {
        let _span = crate::phase_telemetry::span("checkout_snapshot_hash_untracked");
        let file = ctx.private_index("snapshot-pathspec");
        std::fs::write(&file, pathspecs)?;
        add_pathspecs(ctx, index, &file)?;
        ctx.text(&["write-tree"], Some(index))?
    };
    Ok((value, full))
}
