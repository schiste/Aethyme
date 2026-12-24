//! Repeating a tracking fetch.

use super::*;

/// `reconciliation.source` of a repeatable fetch closed without an operator.
pub(crate) const REPEATABLE_FETCH_AUTO_RESOLVED: &str =
    crate::events::FETCH_RECONCILED_REPEATABLE_AUTO_RESOLVED;

/// Whether `args` fetch exactly one branch into its own remote-tracking ref.
///
/// Such a fetch reads the remote and moves one local remote-tracking ref,
/// atomically under Git's own ref lock. It cannot leave the remote in an
/// unknown state, and repeating it converges on whatever the remote holds, so
/// an interrupted or failed attempt never needs anyone to inspect external
/// state. Both spellings the broker issues qualify: the strict profile above
/// and `fetch [--quiet] [--no-tags] [--no-write-commit-graph] <remote>
/// refs/heads/<b>:refs/remotes/<remote>/<b>`. Any other fetch (extra flags,
/// globs, forced or several refspecs, leading global options, a URL remote)
/// keeps the conservative unknown-outcome handling.
pub(crate) fn is_repeatable_tracking_fetch(args: &[String]) -> bool {
    if fetch_footprint(args).is_some() {
        return true;
    }
    let [command, tail @ ..] = args else {
        return false;
    };
    if command != "fetch" {
        return false;
    }
    let mut operands = tail;
    while let Some(option) = operands.first().map(String::as_str) {
        match option {
            "--quiet"
            | "-q"
            | "--verbose"
            | "-v"
            | "--progress"
            | "--no-progress"
            | "--no-tags"
            | "--no-write-commit-graph" => operands = &operands[1..],
            "--" => {
                operands = &operands[1..];
                break;
            }
            _ => break,
        }
    }
    let [remote, refspec] = operands else {
        return false;
    };
    if !ref_component(remote) || remote.contains('/') {
        return false;
    }
    let Some((source, destination)) = refspec.split_once(':') else {
        return false;
    };
    source.strip_prefix("refs/heads/").is_some_and(|branch| {
        ref_component(branch) && destination == format!("refs/remotes/{remote}/{branch}")
    })
}

/// [`is_repeatable_tracking_fetch`] for a journaled operation.
pub(crate) fn records_repeatable_tracking_fetch(operation: &CoordinatedOperation) -> bool {
    operation.provider == OperationProvider::Git
        && serde_json::from_str::<Vec<String>>(&operation.command_json)
            .ok()
            .is_some_and(|command| command.get(1..).is_some_and(is_repeatable_tracking_fetch))
}

/// Close an `outcome_unknown` repeatable fetch without operator inspection.
///
/// The row is kept and becomes `reconciled_failed`: nothing is trusted to
/// have been refreshed, so the next caller simply fetches again. The
/// `operation.fetch_reconciled` event and `reconciliation.source` say it was
/// resolved automatically and why. Returns whether this call resolved it.
pub(crate) fn auto_resolve_repeatable_fetch(
    broker: &mut Broker,
    operation: &CoordinatedOperation,
    deadline: Option<std::time::Instant>,
) -> Result<bool, BrokerOpError> {
    if operation.status != OperationStatus::OutcomeUnknown
        || !records_repeatable_tracking_fetch(operation)
    {
        return Ok(false);
    }
    let started = Instant::now();
    if let Some(host_id) = &operation.host_operation_id {
        crate::host_operations::reconcile_host_operation_with_deadline(
            &broker.host_operation_database_path()?,
            host_id,
            false,
            deadline,
        )?;
    }
    let mut details = serde_json::from_str::<serde_json::Value>(
        operation.details_json.as_deref().unwrap_or("{}"),
    )
    .ok()
    .filter(serde_json::Value::is_object)
    .unwrap_or_else(|| json!({}));
    details["reconciliation"] = json!({
        "source": REPEATABLE_FETCH_AUTO_RESOLVED,
        "outcome": OperationStatus::ReconciledFailed.as_str(),
        "reason": "a fetch only moves one local remote-tracking ref and is safe to repeat; it cannot leave the remote in an unknown state",
        "recovery": "fetch again",
        "resolved_at": unix_now_ms(),
    });
    let resolved = broker
        .store()
        .reconcile_observed_operation(
            operation,
            &details.to_string(),
            OperationStatus::ReconciledFailed,
            operation.exit_code,
        )?
        .is_some();
    if resolved {
        crate::phase_telemetry::add("coordinated_operation_auto_resolved", started.elapsed());
    }
    Ok(resolved)
}
