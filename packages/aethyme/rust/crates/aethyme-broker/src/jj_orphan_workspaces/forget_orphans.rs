//! Forgetting orphaned workspaces, which rewrites jj history.

use super::*;

/// The verdict on one planned orphan under the lock: its name must still
/// name the judged root, no session may record that root now, and the rule
/// must still hold.
pub(crate) fn judge_again(
    orphan: &JjOrphanWorkspace,
    fresh: &Fresh,
    probe: &impl Probe,
) -> Verdict {
    match fresh.listing.get(&orphan.name) {
        None => return Verdict::Keep("no_longer_listed"),
        Some(root) if root.as_deref() != Some(orphan.path.as_path()) => {
            return Verdict::Keep("changed_since_listing");
        }
        Some(_) => {}
    }
    if fresh.owned.owned_by_session(&orphan.path) {
        return Verdict::Keep("owned_by_session");
    }
    judge(
        &RecordedWorkspace {
            name: orphan.name.clone(),
            root: Some(orphan.path.clone()),
        },
        probe,
    )
}

/// Forget the planned orphans: at most `per_pass`, [`BATCH`] per call,
/// each one judged again under the lock immediately before its forget.
pub(crate) fn forget_orphans(
    probe: &impl Probe,
    forgetter: &mut impl Forgetter,
    per_pass: usize,
    deadline: Instant,
    report: &mut JjOrphanWorkspaceReport,
) {
    let take = report.orphans.len().min(per_pass);
    for _ in take..report.orphans.len() {
        report.keep("pass_cap");
    }
    if take < report.orphans.len() {
        report.skipped = Some("pass_cap".into());
    }
    let planned = report.orphans[..take].to_vec();
    for (index, chunk) in planned.chunks(BATCH).enumerate() {
        if Instant::now() >= deadline {
            for _ in planned[index * BATCH..].iter() {
                report.keep("pass_budget");
            }
            report.skipped = Some("pass_budget".into());
            return;
        }
        let mut changed: Vec<&'static str> = Vec::new();
        let mut decide = |fresh: &Fresh| {
            changed.clear();
            chunk
                .iter()
                .filter_map(|orphan| match judge_again(orphan, fresh, probe) {
                    Verdict::Forget => Some(orphan.name.clone()),
                    Verdict::Keep(reason) => {
                        changed.push(reason);
                        None
                    }
                })
                .collect()
        };
        let result = forgetter.forget_locked(&mut decide);
        for reason in changed {
            report.keep(reason);
        }
        match result {
            Ok(names) => {
                if !names.is_empty() {
                    report.forget_batches += 1;
                }
                report.forgotten.extend(names);
            }
            Err(error) => {
                for _ in planned[index * BATCH..].iter() {
                    report.keep("forget_failed");
                }
                report.skipped = Some("forget_failed".into());
                report.error = Some(error);
                return;
            }
        }
    }
}
