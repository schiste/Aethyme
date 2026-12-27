//! Advice on automatic cleanup and environment minimums.

use super::*;

/// Work a verify-only repository's integration branch carries that the
/// published branch lacks.
///
/// Nothing moves integration in verify-only mode, so no session owns such
/// commits: they are left over from when the repository promoted. Before this
/// row they surfaced only after a pull-request merge, as a deferred post-merge
/// cleanup demanding reviewed reconciliation, and the `integration.*` rows above
/// are gated to promoting repositories and to `--refresh`. The check is one
/// ancestry test (plus a count when it fails), so it runs on every status;
/// the patch-level classification is added only when a refreshed status has
/// already computed it.
/// The `status` row summarizing the last unattended auto-cleanup pass (#588):
/// what it removed with which proof, and how many closed checkouts it kept.
/// Omitted until a pass has run or when it found nothing to report.
pub(super) fn push_auto_cleanup_advice(
    view: &mut StatusView,
    report: Option<crate::AutoCleanupReport>,
) {
    let Some(report) = report else {
        return;
    };
    // Routine landed-lane declines (not landed yet, holder still working,
    // dirty worktree) are reported in `landed_session_retirement` only. Evidence
    // the broker could not read is a reason to look.
    let actionable_landed_issue = [
        "policy_unavailable",
        "landing_unknown",
        "holder_unknown",
        "operation_unknown",
    ]
    .iter()
    .any(|reason| report.landed_sessions_declined.contains_key(*reason));
    let actionable_retirement_issue = actionable_landed_issue
        || report.retirement_deferred_reasons.iter().any(|reason| {
            matches!(
                reason,
                crate::SessionRetirementDeferredReason::RetentionPolicyUnavailable { .. }
                    | crate::SessionRetirementDeferredReason::HolderLivenessUnavailable { .. }
                    | crate::SessionRetirementDeferredReason::WorktreeActivityUnavailable { .. }
                    | crate::SessionRetirementDeferredReason::LeaseLivenessUnavailable { .. }
                    | crate::SessionRetirementDeferredReason::OperationEvidenceUnavailable { .. }
                    | crate::SessionRetirementDeferredReason::LegacyArtifactMarkers { .. }
            )
        });
    if report.removed.is_empty()
        && report.kept.is_empty()
        && report.config_error.is_none()
        && report.sessions_retired == 0
        && !actionable_retirement_issue
    {
        return;
    }
    let mut evidence = report
        .removed
        .iter()
        .map(|removed| {
            format!(
                "removed {} (sessions {:?}) by {} against {} at {}",
                removed.worktree,
                removed.sessions,
                removed.proof,
                removed.contained_in,
                short_commit(&removed.containing_commit)
            )
        })
        .collect::<Vec<_>>();
    evidence.extend(
        report
            .kept
            .iter()
            .map(|kept| format!("kept {}: {}", kept.worktree, kept.reason)),
    );
    if report.sessions_retired > 0 {
        evidence.push(format!(
            "retired {} abandoned session(s)",
            report.sessions_retired
        ));
    }
    if report.landed_sessions_examined > 0 {
        let declined = report
            .landed_sessions_declined
            .iter()
            .map(|(reason, count)| format!("{reason}={count}"))
            .collect::<Vec<_>>();
        evidence.push(format!(
            "landed lane judged {} session(s), closed {}, kept: {}",
            report.landed_sessions_examined,
            report.landed_sessions_closed,
            if declined.is_empty() {
                "none".to_string()
            } else {
                declined.join(", ")
            }
        ));
        if report.merged_pull_request_sessions_examined > 0 {
            evidence.push(format!(
                "of those, {} spawned session(s) with every pull request merged were judged \
                 in the session_merged_after_hours window and {} closed",
                report.merged_pull_request_sessions_examined,
                report.merged_pull_request_sessions_closed
            ));
        }
    }
    evidence.extend(
        report
            .retirement_deferred_reasons
            .iter()
            .map(|reason| match reason {
                crate::SessionRetirementDeferredReason::RetentionPolicyUnavailable {
                    message,
                } => format!(
                    "session retirement deferred: retention policy unavailable: {message}"
                ),
                crate::SessionRetirementDeferredReason::DeadlineExceeded { after_session_id } => {
                    format!(
                        "session retirement time budget expired after session {after_session_id}"
                    )
                }
                crate::SessionRetirementDeferredReason::HolderLivenessUnavailable {
                    session_id,
                } => format!(
                    "session {session_id} remains open because its recorded holder could not be checked"
                ),
                crate::SessionRetirementDeferredReason::WorktreeActivityUnavailable {
                    session_id,
                } => format!(
                    "session {session_id} remains open because worktree activity metadata could not be checked"
                ),
                crate::SessionRetirementDeferredReason::OperationGuardBusy { session_id } => format!(
                    "session {session_id} retirement will retry after its admitted session operation finishes"
                ),
                crate::SessionRetirementDeferredReason::OperationActive { session_id } => format!(
                    "session {session_id} remains open because session work or a child operation is active"
                ),
                crate::SessionRetirementDeferredReason::OperationEvidenceUnavailable { session_id } => format!(
                    "session {session_id} remains open because operation or child-use evidence could not be checked"
                ),
                crate::SessionRetirementDeferredReason::LegacyArtifactMarkers {
                    session_id,
                    markers,
                } => format!(
                    "session {session_id} remains open because {markers} artifact-use marker(s) \
                     saved before a device renumber keep its checkout (rule {}); {}",
                    crate::file_lock::artifact_use::LEGACY_MARKER_DEVICE_RENUMBER_RULE,
                    crate::file_lock::artifact_use::legacy_marker_review_hint(*session_id)
                ),
                crate::SessionRetirementDeferredReason::LifecycleBusy { session_id } => format!(
                    "session {session_id} retirement will retry after the repository lifecycle operation"
                ),
                crate::SessionRetirementDeferredReason::DatabaseBusy { session_id } => format!(
                    "session {session_id} retirement will retry after the broker database writer releases its lock"
                ),
                crate::SessionRetirementDeferredReason::CursorBusy => {
                    "session retirement will resume after the broker database writer releases its lock".into()
                }
                crate::SessionRetirementDeferredReason::LeaseLivenessUnavailable {
                    session_id,
                } => format!(
                    "session {session_id} remains open because active leases still hold or their liveness could not be checked"
                ),
                crate::SessionRetirementDeferredReason::MoreSessionsRemain {
                    after_session_id,
                    high_water_session_id,
                } => format!(
                    "session retirement will continue after {after_session_id} through {high_water_session_id}"
                ),
            }),
    );
    if let Some(error) = &report.config_error {
        evidence.push(format!(
            "[cleanup] is invalid, auto-removal is off: {error}"
        ));
    }
    view.advice.push(StatusAdvice {
        id: "cleanup.auto-removal",
        severity: if report.config_error.is_some() || actionable_retirement_issue {
            StatusAdviceSeverity::Warning
        } else {
            StatusAdviceSeverity::Info
        },
        reason: "unattended maintenance retires sessions after the configured idle window and removes closed checkouts only when their work is provably on the remote default branch",
        summary: format!(
            "last auto-cleanup retired {} session(s), removed {} checkout(s), kept {}, deferred {}",
            report.sessions_retired,
            report.removed.len(),
            report.kept.len(),
            report.deferred
        ),
        session_id: None,
        queue_entry_id: None,
        evidence,
        commands: vec!["aethyme broker gc plan --json".into()],
    });
}

/// `environment.below_inferred_minimum` (#1273): a live session's environment
/// is ranked below the profile its changes now require, e.g. after it
/// committed a migration, so an agent that never runs `env status` still sees
/// it. Skipped, and listed in `deferred_checks`, once the status budget is
/// spent: inference reads one diff per session with a live environment.
pub(super) fn push_environment_minimum_advice(view: &mut StatusView, deadline: std::time::Instant) {
    if std::time::Instant::now() >= deadline {
        if !view
            .deferred_checks
            .iter()
            .any(|c| c == "environment_inference")
        {
            view.deferred_checks.push("environment_inference".into());
        }
        return;
    }
    let Ok(Some(store)) = crate::environments::store::EnvironmentStore::open_default_read_only()
    else {
        return;
    };
    let sessions: Vec<(i64, std::path::PathBuf)> = view
        .agents
        .iter()
        .map(|agent| {
            (
                agent.session.id,
                std::path::PathBuf::from(&agent.session.worktree_path),
            )
        })
        .collect();
    for below in crate::environments::infer::below_minimum(&store, &sessions) {
        view.advice.push(StatusAdvice {
            id: "environment.below_inferred_minimum",
            severity: StatusAdviceSeverity::Warning,
            reason: "the session's changes require a higher environment profile than the one running, so its tests may pass against too little",
            summary: format!(
                "session {}: environment {} runs profile {}, below the inferred minimum {}",
                below.session_id, below.env_id, below.profile, below.minimum
            ),
            session_id: Some(below.session_id),
            queue_entry_id: None,
            evidence: below.rules,
            commands: vec![format!("aethyme env up --profile {}", below.minimum)],
        });
    }
}
