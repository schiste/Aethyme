//! Preparing what a trim will cut and keep.

use super::*;

/// Restore, walk, remap and (when due) abandon. `None` when the pass must
/// stop.
pub(super) fn prepare(
    paths: &Paths<'_>,
    settings: &Settings,
    now: SystemTime,
    hooks: &mut Hooks<'_>,
    summary: &mut TrimSummary,
) -> Option<(Protected, Vec<Workspace>)> {
    let repo = paths.repo;
    if settings.mode == Mode::Apply {
        let _span = crate::phase_telemetry::span("jj_op_history_quarantine_restore");
        match restore_quarantine(repo) {
            Ok(restored) => summary.quarantine_restored = restored,
            Err(error) => {
                summary.rule.skip(error.reason());
                return None;
            }
        }
    }
    let count = {
        let _span = crate::phase_telemetry::span("jj_op_history_count");
        count_operation_files(repo)
    };
    let Some(count) = count else {
        summary.rule.skip("operations_unreadable");
        return None;
    };
    summary.operation_files = count;
    let walked = {
        let _span = crate::phase_telemetry::span("jj_op_history_walk");
        Protected::from_heads(repo).and_then(|reachable| {
            let workspaces = discover_workspaces(repo, &reachable.heads)?;
            Ok((reachable, workspaces))
        })
    };
    let (reachable, mut workspaces) = match walked {
        Ok(walked) => walked,
        Err(error) => {
            summary.rule.skip(error.reason());
            return None;
        }
    };
    summary.workspaces = workspaces.len() as u64;
    summary.reachable_operations = reachable.operation_count();
    // Several heads soon after an abandon: an operation may have landed on
    // the old history after the last look (JJ merges the heads on its next
    // command). Report it as a concurrent head, not ordinary divergence.
    if reachable.heads.len() > 1 && abandoned_recently(paths.marker, now, settings.min_age) {
        summary.abandon = Some("concurrent_head".into());
        return None;
    }
    // Every pass: a remap an earlier pass could not finish is retried.
    remap_all(repo, &mut workspaces, &reachable, settings, now, summary);
    if summary.reachable_operations <= settings.trigger() {
        return Some((reachable, workspaces));
    }
    if summary.workspaces_unmapped > 0 {
        summary.abandon = Some("unmapped_workspace".into());
        return Some((reachable, workspaces));
    }
    if !settings.abandon_allowed {
        summary.abandon = Some("concurrent_head_unresolved".into());
        return Some((reachable, workspaces));
    }
    advance::advance_all(repo, &mut workspaces, &reachable, settings, now, summary);
    let pinned: BTreeSet<String> = workspaces
        .iter()
        .map(|workspace| workspace.operation.clone())
        .collect();
    if settings.mode == Mode::DryRun {
        let (abandoned, outcome) = estimate_abandon(repo, &reachable, settings.keep, &pinned);
        summary.operations_abandoned = abandoned;
        summary.abandon = Some(outcome.into());
        return Some((reachable, workspaces));
    }
    // Recorded before JJ runs: files it orphans keep their old times.
    let previous = read_bounded(paths.marker);
    if write_marker(paths.marker, now).is_err() {
        summary.abandon = Some("failed".into());
        return Some((reachable, workspaces));
    }
    let abandoned = {
        let _span = crate::phase_telemetry::span("jj_op_history_abandon");
        (hooks.abandon)(settings.keep, &pinned, &workspaces)
    };
    let not_abandoned = match abandoned {
        Ok(Abandon::Abandoned) => None,
        Ok(Abandon::Pinned) => Some("pinned"),
        Ok(Abandon::Refused(reason)) => Some(reason),
        Err(error) => {
            summary.abandon = Some("failed".into());
            crate::warn_unrecorded("trim the JJ operation history", Err::<(), _>(error));
            // Killed or failing after JJ already moved the heads, the
            // abandon may have applied: remap as after a success. The
            // record stays either way.
            if read_heads(repo).ok().as_ref() == Some(&reachable.heads) {
                return Some((reachable, workspaces));
            }
            None
        }
    };
    if let Some(outcome) = not_abandoned {
        // Nothing was abandoned: the earlier record stands.
        let restored = match &previous {
            Some(bytes) => replace_file(paths.marker, bytes),
            None => std::fs::remove_file(paths.marker),
        };
        crate::warn_unrecorded("restore the JJ abandon record", restored);
        summary.abandon = Some(outcome.into());
        return Some((reachable, workspaces));
    }
    if summary.abandon.is_none() {
        summary.abandon = Some("abandoned".into());
    }
    // An operation another process committed on the old history while JJ
    // rewrote it is a second head whose only common ancestor with the new
    // one may be the root: JJ merges them on its next command. Leave the
    // record (the next passes wait) and delete nothing now.
    if !matches!(read_heads(repo), Ok(heads) if heads.len() == 1) {
        summary.abandon = Some("concurrent_head".into());
        return None;
    }
    let rewalked = {
        let _span = crate::phase_telemetry::span("jj_op_history_walk");
        Protected::from_heads(repo)
    };
    let after = match rewalked {
        Ok(after) => after,
        Err(error) => {
            summary.rule.skip(error.reason());
            return None;
        }
    };
    let before = summary.reachable_operations;
    summary.reachable_operations = after.operation_count();
    summary.operations_abandoned = before.saturating_sub(summary.reachable_operations);
    remap_all(repo, &mut workspaces, &after, settings, now, summary);
    // Once more: an operation that landed after the first look.
    #[cfg(test)]
    tests::before_late_heads_check();
    if !matches!(read_heads(repo), Ok(heads) if heads.len() == 1) {
        summary.abandon = Some("concurrent_head".into());
        return None;
    }
    Some((after, workspaces))
}
