//! A push that timed out.

use super::*;

/// How long a remote read that settles an unknown push may take. It runs
/// after a timeout or under another write's lanes, so it is short: a remote
/// too slow to answer leaves the outcome unknown, as before.
pub(super) const UNKNOWN_PUSH_REMOTE_READ_BUDGET: Duration = Duration::from_secs(15);

/// The bound on the remote read that plans a push before its hook runs.
pub(super) const PRE_LANE_REMOTE_READ_BUDGET: Duration = Duration::from_secs(60);

/// After a push whose transfer was cut off, read the destinations once,
/// through the verified push endpoint bound to the operation's recorded
/// `repository` (a remote whose push URL no longer resolves to it proves
/// nothing). Returns the observed outcome (`succeeded` when every destination
/// holds the proposed commit, `failed` when every one is still at its old
/// value, `None` otherwise or when the read fails) with the journal value.
///
/// Only `succeeded` is proof on its own: a late server-side update can only
/// set the same value. `failed` proves nothing alone (a cut-off transfer may
/// still land); the caller pairs it with trace evidence that nothing was sent.
pub(super) fn observe_timed_out_push(
    repo: &crate::GitRepo,
    repository: &str,
    planning: &PushPlanning,
) -> Option<(Option<&'static str>, serde_json::Value)> {
    let PushPlanning::Planned(plan) = planning else {
        return None;
    };
    let _span = crate::phase_telemetry::span("push_timeout_remote_read");
    let destination_refs = plan
        .destinations
        .iter()
        .map(|destination| destination.destination_ref.clone())
        .collect::<Vec<_>>();
    let observed = crate::git::with_git_deadline(UNKNOWN_PUSH_REMOTE_READ_BUDGET, || {
        repo.checked_push_remote_ref_oids(&plan.remote, repository, &destination_refs)
    });
    let Ok(observed) = observed else {
        crate::phase_telemetry::add("push_timeout_remote_unverified", Duration::ZERO);
        return None;
    };
    let observation = classify_exact_push_observation(plan, &observed);
    let mut value = planning.journal_value().expect("planned push");
    value["evidence"] = json!({
        "classification": observation.classification,
        "source": "post_timeout_remote_read",
        "destinations": observation.destinations,
    });
    Some((observation.outcome, value))
}

/// The settled status of a push stopped at its deadline, from the verified
/// remote read and the trace: every destination at the proposed commit is
/// `succeeded`; every one still at its old value *and* a trace showing Git
/// was still inside its own `pre-push` hook is `failed` (nothing sent);
/// anything else stays `None` (unknown).
pub(super) fn settle_timed_out_push(
    observed: Option<Option<&'static str>>,
    killed_in_hook: bool,
) -> Option<OperationStatus> {
    match observed {
        Some(Some("succeeded")) => Some(OperationStatus::Succeeded),
        Some(Some("failed")) if killed_in_hook => Some(OperationStatus::Failed),
        _ => None,
    }
}
