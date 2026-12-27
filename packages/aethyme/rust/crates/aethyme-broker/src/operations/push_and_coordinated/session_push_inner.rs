//! The reconciliation of a session push.

use super::*;

pub(super) fn try_reconcile_session_push_inner(
    broker: &mut Broker,
    operation: &CoordinatedOperation,
    deadline: AdmissionDeadline,
) -> Result<bool, BrokerOpError> {
    if operation.provider != OperationProvider::Git
        || operation.status != OperationStatus::OutcomeUnknown
        || operation.effect == OperationEffect::Read
    {
        return Ok(false);
    }
    // The destination the push wrote: its session's own branch, or its
    // session's own rescue ref.
    let branch_ref = match own_session_branch_scope(broker, operation) {
        Some(scope) => scope.trim_start_matches("git-ref/").to_string(),
        None => match own_rescue_ref(operation) {
            Some(rescue_ref) => rescue_ref,
            None => return Ok(false),
        },
    };
    let mut details = operation
        .details_json
        .as_deref()
        .and_then(|value| serde_json::from_str::<serde_json::Value>(value).ok())
        .unwrap_or_else(|| json!({}));
    let Some(plan) = details
        .get("push_reconciliation")
        .filter(|push| push["planning"].as_str() == Some("planned"))
        .and_then(|push| serde_json::from_value::<ExactPushPlan>(push["plan"].clone()).ok())
    else {
        return Ok(false);
    };
    let [destination] = plan.destinations.as_slice() else {
        return Ok(false);
    };
    if destination.destination_ref != branch_ref
        || destination.proposed_sha.len() != 40
        || !destination
            .proposed_sha
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
    {
        return Ok(false);
    }
    let _span = crate::phase_telemetry::span("unknown_push_auto_reconcile");
    // Prove the provider gone *before* the remote read: a provider still
    // alive during the read could land the push after it and then exit, so
    // an old value read before its exit proves nothing. Checked only when the
    // push is old enough for a `failed` settlement at all; `succeeded` needs
    // no provider proof, so the read still runs when this answers no.
    let ended_at = operation.finished_at.unwrap_or(operation.updated_at);
    let ended_ms_ago = unix_now_ms().saturating_sub(ended_at);
    let provider_gone =
        ended_ms_ago >= UNKNOWN_PUSH_SETTLE_AGE_MS && recorded_provider_gone(&details);
    let budget = deadline
        .remaining()
        .map_or(UNKNOWN_PUSH_REMOTE_READ_BUDGET, |left| {
            left.min(UNKNOWN_PUSH_REMOTE_READ_BUDGET)
        });
    let refs = vec![destination.destination_ref.clone()];
    let observed = crate::git::with_git_deadline(budget, || {
        broker.repo_handle().checked_push_remote_ref_oids(
            &plan.remote,
            &operation.repository,
            &refs,
        )
    });
    let Ok(observed) = observed else {
        crate::phase_telemetry::add("unknown_push_auto_reconcile_unavailable", Duration::ZERO);
        return Ok(false);
    };
    let observation = classify_exact_push_observation(&plan, &observed);
    // At the proposed commit: succeeded. At the old value long after the
    // push ended: it did not happen. A missing branch whose old value was a
    // commit, a third value, or the old value too soon after: unknown.
    let status =
        match settle_unknown_session_push(observation.outcome, ended_ms_ago, || provider_gone) {
            Ok(status) => status,
            Err(left_unknown) => {
                crate::phase_telemetry::add(left_unknown, Duration::ZERO);
                return Ok(false);
            }
        };
    let succeeded = status == OperationStatus::ReconciledSucceeded;
    if let Some(host_id) = &operation.host_operation_id {
        crate::host_operations::reconcile_host_operation_with_deadline(
            &broker.host_operation_database_path()?,
            host_id,
            succeeded,
            deadline.at,
        )?;
    }
    details["reconciliation"] = json!({
        "source": "session_push_remote_read",
        "outcome": status.as_str(),
        "remote": plan.remote,
        "destinations": observation.destinations,
        "observed_at": unix_now_ms(),
    });
    let settled = broker
        .store()
        .reconcile_observed_operation(operation, &details.to_string(), status, operation.exit_code)?
        .is_some();
    if settled {
        crate::phase_telemetry::add(
            if succeeded {
                "unknown_push_auto_reconcile_succeeded"
            } else {
                "unknown_push_auto_reconcile_failed"
            },
            Duration::ZERO,
        );
    }
    Ok(settled)
}
