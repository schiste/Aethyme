//! Carrying out one decision: retarget, then delete.

use super::*;

/// Carry out (or, without `apply`, only describe) the decisions in order.
/// For each deletion: re-read the session rules and the head pull requests,
/// retarget every based pull request from this branch and confirm it, list
/// the based pull requests again and require none, then delete under the
/// lease. At most `max_deletions` deletions; the first failed write stops the
/// run so the caller backs off, and every later deletion is deferred.
pub(crate) fn execute<E: CleanupEffects + ?Sized>(
    effects: &mut E,
    repository: &str,
    decisions: Vec<(i64, String, BranchDecision)>,
    max_deletions: usize,
    apply: bool,
) -> Execution {
    let mut items = Vec::new();
    let mut stopped: Option<String> = None;
    let mut deletions = 0;
    let mut retarget_count = 0;
    let mut skipped_count = 0;
    let mut lookup_failures = 0;
    for (session_id, branch, decision) in decisions {
        match decision {
            BranchDecision::Keep { reason, detail } => {
                if reason == KeepReason::LookupFailed {
                    lookup_failures += 1;
                }
                items.push(item(session_id, &branch, "kept", reason.as_str(), detail));
            }
            BranchDecision::Absent { pr_number } => {
                let mut absent = item(session_id, &branch, "absent", "remote_absent", None);
                absent.pr_number = pr_number;
                items.push(absent);
            }
            BranchDecision::Delete {
                expected_oid,
                pr_number,
                retargets,
            } => {
                let mut report = item(session_id, &branch, "would_delete", "merged", None);
                report.pr_number = Some(pr_number);
                report.expected_oid = Some(expected_oid.clone());
                report.retargets = retargets
                    .iter()
                    .map(|planned| RetargetReport {
                        pull_request: planned.pull_request,
                        to: planned.to.clone(),
                        outcome: "planned".into(),
                    })
                    .collect();
                if !apply {
                    items.push(report);
                    continue;
                }
                if stopped.is_some() || deletions >= max_deletions {
                    report.outcome = "deferred".into();
                    report.reason = if stopped.is_some() {
                        "run_stopped".into()
                    } else {
                        "run_bound_reached".into()
                    };
                    items.push(report);
                    continue;
                }
                let mut keep_now = |report: &mut CleanupItemReport, (reason, detail): Kept| {
                    if reason == KeepReason::LookupFailed {
                        lookup_failures += 1;
                    }
                    report.outcome = "kept".into();
                    report.reason = reason.as_str().into();
                    report.detail = detail;
                };
                if let Err(kept) = recheck_before_writes(&*effects, &branch, &expected_oid) {
                    for retarget in &mut report.retargets {
                        retarget.outcome = "not_attempted".into();
                    }
                    keep_now(&mut report, kept);
                    items.push(report);
                    continue;
                }
                let mut failure = None;
                for retarget in &mut report.retargets {
                    let owner = effects.branch_owner(&retarget.to);
                    match retarget_confirmed(
                        effects,
                        session_id,
                        repository,
                        retarget.pull_request,
                        &branch,
                        &retarget.to,
                        owner,
                    ) {
                        Ok(RetargetOutcome::Retargeted) => {
                            retarget_count += 1;
                            retarget.outcome = "retargeted".into();
                        }
                        Ok(RetargetOutcome::AlreadyTargeted) => {
                            retarget.outcome = "already_targeted".into();
                        }
                        Ok(RetargetOutcome::MovedByOther { current }) => {
                            skipped_count += 1;
                            retarget.outcome = format!("skipped_moved (now based on {current})");
                        }
                        Err(error) => {
                            retarget.outcome = "failed".into();
                            failure = Some(format!(
                                "retargeting #{} to {} was not confirmed: {error}",
                                retarget.pull_request, retarget.to
                            ));
                            break;
                        }
                    }
                }
                if failure.is_none()
                    && let Err(kept) = recheck_base_after_retargets(&*effects, &branch)
                {
                    keep_now(&mut report, kept);
                    items.push(report);
                    continue;
                }
                let result = match failure {
                    Some(failure) => Err(failure),
                    None => effects.delete_remote_branch(session_id, &branch, &expected_oid),
                };
                match result {
                    Ok(()) => {
                        deletions += 1;
                        report.outcome = "deleted".into();
                    }
                    Err(error) => {
                        report.outcome = "failed".into();
                        report.reason = "write_failed".into();
                        report.detail = Some(error.clone());
                        stopped = Some(error);
                    }
                }
                items.push(report);
            }
        }
    }
    Execution {
        items,
        stopped,
        retargets: retarget_count,
        retargets_skipped: skipped_count,
        lookup_failures,
    }
}
