//! Hashing the working state and comparing it to a snapshot.

use super::*;

/// The `working_tree_hash` of `folder`: exactly the value `snapshot_checkout_at`
/// records, computed by the same helpers (`working_state_index`,
/// `working_state_trees`) so the two cannot drift apart. The tracked set is
/// the checkout's index (staged deletions and force-added ignored files
/// included), not HEAD's, which is why this is NOT the tree
/// `GitRepo::working_tree_hash` names when the index differs from HEAD for
/// ignored paths. Assume-unchanged and skip-worktree entries refuse
/// (`SnapshotError::IndexFlags`) and so do unsaved submodules
/// (`SnapshotError::SubmoduleUnsaved`), as the snapshot does.
pub(in super::super) fn working_tree_hash_of(folder: &Path) -> Result<String, SnapshotError> {
    Ok(working_state_of(folder)?.full_tree)
}

/// Whether `folder` is still the state the snapshot `envelope` holds: the
/// same full tree as `recorded_hash`, and the same staged content. The full
/// tree alone cannot see staged content that the working file no longer shows
/// (a blob staged and then edited back), which a removal would lose, so the
/// real index's tree is also compared with the tree of the snapshot's index
/// commit. An unmerged index has no tree: its stage listing is compared with
/// that of the index the snapshot stored (`git-state/index`).
pub(in super::super) fn checkout_matches_snapshot(
    folder: &Path,
    envelope: &str,
    recorded_hash: &str,
) -> Result<bool, SnapshotError> {
    let state = working_state_of(folder)?;
    if state.full_tree != recorded_hash {
        return Ok(false);
    }
    let ctx = Ctx::new(folder, None)?;
    let Some(index_tree) = state.index_tree else {
        let _span = crate::phase_telemetry::span("checkout_snapshot_hash_stored_index");
        let stored = ctx.private_index("snapshot-stored");
        let Some(blob) =
            ctx.probe_bytes(&["cat-file", "blob", &format!("{envelope}:git-state/index")])?
        else {
            return Ok(false);
        };
        std::fs::write(&stored, blob)?;
        let held = ctx.bytes(&["ls-files", "--stage", "-z"], Some(&stored), None, true)?;
        return Ok(held == state.stage);
    };
    let Some(work) = ctx.probe(&["rev-parse", "--verify", "--quiet", &format!("{envelope}^1")])?
    else {
        return Ok(false);
    };
    let held = ctx.probe(&[
        "rev-parse",
        "--verify",
        "--quiet",
        &format!("{work}^2^{{tree}}"),
    ])?;
    Ok(held.as_deref() == Some(index_tree.as_str()))
}

fn working_state_of(folder: &Path) -> Result<WorkingState, SnapshotError> {
    let _git_scope = crate::phase_telemetry::git_caller("snapshot");
    let _span = crate::phase_telemetry::span("checkout_snapshot_hash");
    let ctx = Ctx::new(folder, None)?;
    let born = ctx
        .probe(&["rev-parse", "--verify", "--quiet", "HEAD^{tree}"])?
        .is_some();
    let real_index = crate::git::checked_worktree_git_dir(folder)?.map(|dir| dir.join("index"));
    let index = working_state_index(&ctx, real_index.as_deref(), born.then_some("HEAD"))?;
    // Every check runs against the private copy, the one `add -u` refreshes,
    // so nothing can change between a check and the copy.
    let flagged =
        flagged_index_entries(&ctx.bytes(&["ls-files", "-v", "-z"], Some(&index), None, true)?);
    if !flagged.is_empty() {
        return Err(SnapshotError::IndexFlags {
            paths: flagged.into_iter().take(PATHS_NAMED).collect(),
        });
    }
    let stage = ctx.bytes(&["ls-files", "--stage", "-z"], Some(&index), None, true)?;
    let unsaved = unsaved_submodules(&ctx, &stage)?;
    if !unsaved.is_empty() {
        return Err(SnapshotError::SubmoduleUnsaved { paths: unsaved });
    }
    let unmerged = super::stage_listing::unmerged(&stage)?;
    let index_tree = if unmerged {
        None
    } else {
        Some(ctx.text(&["write-tree"], Some(&index))?)
    };
    let pathspecs = {
        let _span = crate::phase_telemetry::span("checkout_snapshot_hash_untracked_list");
        let listed = ctx.bytes(
            &["ls-files", "--others", "--exclude-standard", "-z"],
            Some(&index),
            None,
            true,
        )?;
        crate::git::untracked_hash_pathspecs(&listed)?
    };
    let (_, full_tree) = working_state_trees(&ctx, &index, &pathspecs, |_| Ok(()))?;
    Ok(WorkingState {
        index_tree,
        stage,
        full_tree,
    })
}

/// The private index both the snapshot's full tree and `working_tree_hash_of`
/// start from: a copy of the checkout's real index (its tracked set, newly
/// staged files included), or `base`'s tree when there is no index file.
pub(super) fn working_state_index(
    ctx: &Ctx<'_>,
    real: Option<&Path>,
    base: Option<&str>,
) -> Result<PathBuf, SnapshotError> {
    let _span = crate::phase_telemetry::span("checkout_snapshot_hash_index_copy");
    let index = ctx.private_index("snapshot-tree");
    match real {
        Some(real) if real.is_file() => copy_index_for_refresh(ctx, real, &index)?,
        _ => {
            if let Some(base) = base {
                ctx.bytes(&["read-tree", base], Some(&index), None, true)?;
            }
        }
    }
    Ok(index)
}
