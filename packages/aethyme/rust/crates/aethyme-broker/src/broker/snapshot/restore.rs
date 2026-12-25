//! Restoring a checkout from a snapshot.

use super::*;

/// Apply the snapshot of `session_id` to the fresh checkout `folder` with
/// `git stash apply --index`, then verify the result against the recorded
/// `working_tree_hash` (only when the checkout is at the snapshot's HEAD: a
/// moved base is applied on the new tip and reported as such).
pub(crate) fn restore_from_snapshot(
    folder: &Path,
    session_id: i64,
    deadline: Instant,
) -> Result<RestoreReport, RestoreError> {
    let _deadline = crate::git::limit_git_until(deadline);
    let _span = crate::phase_telemetry::span("checkout_snapshot_restore");
    let result = restore_inner(folder, session_id);
    crate::phase_telemetry::add(
        match &result {
            Ok(_) => "checkout_snapshot_restore_ok",
            Err(RestoreError::Conflicted { .. }) => "checkout_snapshot_restore_conflicted",
            Err(RestoreError::VerifyFailed { .. }) => "checkout_snapshot_restore_verify_failed",
            Err(_) => "checkout_snapshot_restore_failed",
        },
        Duration::ZERO,
    );
    result
}

fn restore_inner(folder: &Path, session_id: i64) -> Result<RestoreReport, RestoreError> {
    let ctx = Ctx::new(folder, None)?;
    let ref_name = snapshot_ref(session_id);
    let envelope = ctx
        .probe(&[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{ref_name}^{{commit}}"),
        ])?
        .ok_or(RestoreError::NoSnapshot)?;
    let (snapshot, _) = describe_existing(&ctx, &envelope)?.ok_or(RestoreError::NoSnapshot)?;
    let current = ctx.probe(&["rev-parse", "--verify", "--quiet", "HEAD^{commit}"])?;
    let base_moved = current.as_deref() != Some(snapshot.head.as_str());
    let applied = ctx.call(
        &["stash", "apply", "--index", &snapshot.worktree_commit],
        None,
        None,
        true,
        &[],
    )?;
    if !applied.status.success() {
        let unmerged = ctx.text(&["diff", "--name-only", "--diff-filter=U"], None)?;
        let mut paths: Vec<String> = unmerged.lines().map(str::to_string).collect();
        if paths.is_empty() {
            paths.push(
                String::from_utf8_lossy(&applied.stderr)
                    .lines()
                    .next()
                    .unwrap_or("stash apply failed")
                    .to_string(),
            );
        }
        return Err(RestoreError::Conflicted { paths });
    }
    if base_moved {
        return Ok(RestoreReport {
            base_moved: true,
            verified: false,
        });
    }
    let actual = working_tree_hash_of(folder)?;
    if actual != snapshot.working_tree_hash {
        return Err(RestoreError::VerifyFailed {
            expected: snapshot.working_tree_hash,
            actual,
        });
    }
    Ok(RestoreReport {
        base_moved: false,
        verified: true,
    })
}
