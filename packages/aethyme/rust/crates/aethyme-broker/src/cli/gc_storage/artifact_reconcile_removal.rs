//! Reconciling the artifact use records of one repository.

use super::*;

pub(super) fn run_gc_artifact_use_reconcile(parsed: Parsed) -> Result<(), UsageError> {
    if parsed.positional.len() == 2 && parsed.positional[1] == "reconcile-all" {
        return run_gc_artifact_use_reconcile_all(parsed);
    }
    if parsed.positional.len() != 4 || parsed.positional[1] != "reconcile" {
        return Err(UsageError::Message(
            "usage: aethyme broker gc artifact-use reconcile <plan|apply> <exact-session-id> [--confirm <sha256>] [--json], or aethyme broker gc artifact-use reconcile-all [--apply] [--json]".into(),
        ));
    }
    let action = parsed.positional[2].as_str();
    let session_id = parsed.positional[3]
        .parse::<i64>()
        .ok()
        .filter(|session_id| *session_id > 0)
        .ok_or_else(|| {
            UsageError::Message(
                "artifact-use reconciliation requires a positive exact session id".into(),
            )
        })?;
    let confirmed_digest = match action {
        "plan" if parsed.confirm.is_none() => None,
        "plan" => {
            return Err(UsageError::Message(
                "artifact-use reconciliation plan does not accept --confirm".into(),
            ));
        }
        "apply" => {
            let confirm = parsed.confirm.as_deref().ok_or_else(|| {
                UsageError::Message(
                    "artifact-use reconciliation apply requires --confirm <sha256>".into(),
                )
            })?;
            if !crate::reclaim::is_reclaim_plan_digest(confirm) {
                return Err(UsageError::Message(
                    "artifact-use reconciliation --confirm must be a 64-character hexadecimal SHA-256".into(),
                ));
            }
            Some(confirm.to_owned())
        }
        other => {
            return Err(UsageError::Message(format!(
                "unknown artifact-use reconciliation action {other:?}; expected plan or apply"
            )));
        }
    };

    let mut broker = open_broker(true)?;
    // An operator's explicit apply is foreground work: it does not yield to
    // queued lifecycle waiters, it only refuses while the lock is held.
    let _foreground = crate::file_lock::ForegroundLifecycleTryClaim::enter();
    let _lifecycle_claim = if action == "apply" {
        Some(
            broker
                .try_claim_worktree_lifecycle("artifact_use_reconcile")?
                .ok_or_else(|| {
                    UsageError::Message("worktree lifecycle is busy; retry later".into())
                })?,
        )
    } else {
        None
    };
    let session = broker.store().session(session_id)?;
    let checkout_root = PathBuf::from(&session.worktree_path);
    let cohort = match broker.closed_artifact_checkout_cohort_for_session_readonly(
        session_id,
        &checkout_root,
        None,
    )? {
        crate::auto_cleanup::ClosedArtifactCheckoutCohortResolution::Available(cohort) => cohort,
        crate::auto_cleanup::ClosedArtifactCheckoutCohortResolution::Unavailable(reason) => {
            return Err(UsageError::Message(artifact_use_refusal_message(
                reason,
                session_id,
                !session.status.is_closed(),
                session.cleanup_state == crate::types::SessionCleanupState::Cleaned,
            )));
        }
    };

    let cwd = std::env::current_dir()
        .map_err(|error| UsageError::Message(format!("cannot resolve cwd: {error}")))?;
    let repository = crate::GitRepo::discover(&cwd)?;
    let primary_root = repository.main_root()?;
    let git_common_dir = repository.git_common_dir()?;
    let repository_key = crate::host_state::repository_key(&primary_root, Some(&git_common_dir));
    let host_database = broker.host_operation_database_path()?;
    let registry = crate::worktree_registry::artifact_use_primary_root_witness_guard(
        &host_database,
        &primary_root,
        &repository_key,
    )?;

    match action {
        "plan" => {
            let plan = crate::file_lock::artifact_use::plan_artifact_use_marker_reconciliation(
                &primary_root,
                &checkout_root,
                session_id,
                &cohort,
                &registry,
            )?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&plan)?);
            } else {
                render_artifact_use_reconcile_plan(&plan);
            }
        }
        "apply" => {
            let report = crate::file_lock::artifact_use::apply_artifact_use_marker_reconciliation(
                &primary_root,
                &checkout_root,
                session_id,
                &cohort,
                &registry,
                confirmed_digest.as_deref().expect("validated above"),
            )?;
            let stopped = report.stopped.as_ref().map(|stop| {
                format!(
                    "artifact-use reconciliation stopped at {} ({:?}): {}",
                    stop.marker_filename, stop.kind, stop.reason
                )
            });
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                render_artifact_use_reconcile_report(&report);
            }
            if let Some(message) = stopped {
                return Err(UsageError::Message(format!(
                    "{message}; per-marker outcomes were emitted above"
                )));
            }
        }
        _ => unreachable!("action was validated above"),
    }
    Ok(())
}
