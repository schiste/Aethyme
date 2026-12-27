//! The snapshots a checkout already has.

use super::*;

/// The ref of a session's snapshot.
pub(crate) fn snapshot_ref(session_id: i64) -> String {
    format!("{SNAPSHOT_REF_PREFIX}{session_id}")
}

pub(super) fn describe_existing(
    ctx: &Ctx<'_>,
    envelope: &str,
) -> Result<Option<(Snapshot, String)>, SnapshotError> {
    let Some(message) = ctx.probe(&["log", "-1", "--format=%B", envelope])? else {
        return Ok(None);
    };
    let (Some(head), Some(hash)) = (
        message_field(&message, "head"),
        message_field(&message, "working_tree_hash"),
    ) else {
        return Ok(None);
    };
    let Some(worktree_commit) = ctx.probe(&["rev-parse", "--verify", &format!("{envelope}^1")])?
    else {
        return Ok(None);
    };
    let flags = message_field(&message, "flags").unwrap_or_default();
    Ok(Some((
        Snapshot {
            envelope: envelope.to_string(),
            worktree_commit,
            head,
            working_tree_hash: hash,
            reused: true,
            pins: 0,
            detached: flags.contains("detached"),
            unborn: flags.contains("unborn"),
            unmerged: flags.contains("unmerged"),
        },
        message,
    )))
}

/// Whether the snapshot holds more than its HEAD commit: unmerged entries,
/// untracked files (U), or an index or working tree that differs from H's
/// tree. A removal of such a checkout loses its edits from sight unless the
/// snapshot is restored on reuse.
pub(in super::super) fn holds_more_than_head(
    folder: &Path,
    snapshot: &Snapshot,
) -> Result<bool, SnapshotError> {
    if snapshot.unmerged {
        return Ok(true);
    }
    let ctx = Ctx::new(folder, None)?;
    let tree_of =
        |commit: &str| ctx.probe(&["rev-parse", "--verify", &format!("{commit}^{{tree}}")]);
    let head_tree = tree_of(&snapshot.head)?;
    let work = snapshot.worktree_commit.as_str();
    if tree_of(work)? != head_tree || tree_of(&format!("{work}^2"))? != head_tree {
        return Ok(true);
    }
    Ok(ctx
        .probe(&["rev-parse", "--verify", "--quiet", &format!("{work}^3")])?
        .is_some())
}

/// The HEAD commit the snapshot of `session_id` records, and whether it is
/// the empty root of an unborn HEAD, read from the repository `folder`
/// belongs to.
pub(in super::super) fn snapshot_head_of(folder: &Path, session_id: i64) -> Option<(String, bool)> {
    let ctx = Ctx::new(folder, None).ok()?;
    let envelope = ctx
        .probe(&[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{}^{{commit}}", snapshot_ref(session_id)),
        ])
        .ok()??;
    let snapshot = describe_existing(&ctx, &envelope).ok()??.0;
    Some((snapshot.head, snapshot.unborn))
}
