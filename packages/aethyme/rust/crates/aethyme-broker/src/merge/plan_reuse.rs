//! Reusing the preflight plan under a proven history view.

use super::*;

pub(super) fn build_or_reuse_submission_plan(
    repo: &GitRepo,
    prepared: Option<PreparedSubmissionPlan>,
    entry: &MergeQueueEntry,
    session: &crate::types::Session,
    session_head: &str,
    integration_head: &str,
    build: impl FnOnce() -> Result<SubmissionPlan, BrokerOpError>,
) -> Result<SubmissionPlan, BrokerOpError> {
    if let Some(prepared) = prepared
        && prepared.matches(entry, session, session_head, integration_head)
        // An incomplete or overridden Git history can change the graph view
        // without changing these object IDs. Reuse only in the ordinary,
        // complete history view, checked again after the preflight pass.
        && repo.has_complete_unmodified_history().unwrap_or(false)
    {
        return Ok(prepared.plan);
    }
    build()
}

/// Read the history view a submission plan or replay is about to run under,
/// holding the shared lanes only for this check.
pub(super) fn read_submission_history_view(
    main_root: &Path,
    repo: &GitRepo,
    store: &crate::BrokerStore,
    wait: std::time::Duration,
) -> HistoryViewRead<HistoryViewSnapshot> {
    let started = std::time::Instant::now();
    let snapshot = read_plain_history_view(main_root, repo, store, wait, |store, repository| {
        Ok(HistoryViewSnapshot {
            repository: repository.to_owned(),
            generation: store.latest_coordinated_operation_id(repository)?,
            pending: crate::operations::pending_repository_wide_writes(store, repository)?,
        })
    });
    crate::phase_telemetry::add(PLAN_REUSE_SNAPSHOT_HOLD, started.elapsed());
    snapshot
}

/// Read the history view before preflight planning. `None` gives the reuse
/// up: the consumer reads the view itself and builds the plan afresh.
pub(super) fn capture_submission_plan_history_view(
    main_root: &Path,
    repo: &GitRepo,
    store: &crate::BrokerStore,
) -> Option<HistoryViewSnapshot> {
    match read_submission_history_view(main_root, repo, store, std::time::Duration::ZERO) {
        HistoryViewRead::Read(snapshot) => Some(snapshot),
        HistoryViewRead::NotApplicable(_) | HistoryViewRead::Unavailable(_) => {
            crate::phase_telemetry::add(PLAN_REUSE_UNAVAILABLE, std::time::Duration::ZERO);
            None
        }
    }
}

/// Whether the history view `snapshot` read is provably the view now: still
/// plain, and no repository-wide Git write queued after it or started since
/// one it saw queued. Holds the shared lanes only for this check. `Err` names
/// why it could not be proven; the caller builds afresh or refuses.
pub(super) fn validate_submission_history_view(
    main_root: &Path,
    repo: &GitRepo,
    store: &crate::BrokerStore,
    snapshot: &HistoryViewSnapshot,
) -> Result<(), &'static str> {
    let started = std::time::Instant::now();
    let unchanged = read_plain_history_view(
        main_root,
        repo,
        store,
        CONSUMER_VIEW_WAIT,
        |store, repository| {
            Ok(repository == snapshot.repository
                && !crate::operations::repository_wide_write_since(
                    store,
                    repository,
                    snapshot.generation,
                    &snapshot.pending,
                )?)
        },
    );
    crate::phase_telemetry::add(PLAN_REUSE_VALIDATE_HOLD, started.elapsed());
    match unchanged {
        HistoryViewRead::Read(true) => Ok(()),
        HistoryViewRead::Read(false) => Err(VIEW_WIDE_WRITE_RAN),
        HistoryViewRead::NotApplicable(cause) | HistoryViewRead::Unavailable(cause) => Err(cause),
    }
}
