//! Running gates for a session or for the whole checkout.

use super::*;

pub(super) fn gates_run_all(parsed: &Parsed) -> Result<(), UsageError> {
    if parsed.session.is_some() {
        return Err(UsageError::Message(
            "gates run takes --session <id> or --all, not both".into(),
        ));
    }
    let cwd = std::env::current_dir()
        .map_err(|err| UsageError::Message(format!("cannot resolve cwd: {err}")))?;
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    let policy = cache_policy(parsed.no_cache);
    let outcomes = if let Some(gate) = parsed.only.as_deref() {
        broker.run_named_gate_for_checkout_with_policy(&cwd, gate, policy)?
    } else {
        broker.run_all_gates_with_policy(&cwd, policy)?
    };
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&outcomes)?);
    } else {
        for outcome in &outcomes {
            print_outcome_row(outcome);
            render_gate_failure_tail(outcome);
        }
    }
    // Unlike --session runs, --all is the CI entrypoint:
    // the exit code must be conclusive in --json mode too.
    if outcomes
        .iter()
        .any(|outcome| outcome.status != crate::GateStatus::Pass)
    {
        return Err(UsageError::Message("one or more gates did not pass".into()));
    }
    Ok(())
}

pub(super) fn gates_run(parsed: &Parsed) -> Result<(), UsageError> {
    let session = parsed.session.ok_or(UsageError::Message(
        "gates run requires --session <id> (or --all)".into(),
    ))?;
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    let policy = cache_policy(parsed.no_cache);
    let outcomes = if let Some(gate) = parsed.only.as_deref() {
        broker.run_named_gate_with_policy(session, gate, policy)?
    } else {
        broker.run_gates_with_policy(session, policy)?
    };
    crate::agent_hook::knowledge::refusal::checking(session);
    crate::agent_hook::knowledge::refusal::failed(&outcomes);
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&outcomes)?);
    } else if outcomes.is_empty() {
        out!("No gates affected — nothing to run.");
    } else {
        let mut failed = false;
        for outcome in &outcomes {
            print_outcome_row(outcome);
            render_gate_failure_tail(outcome);
            failed |= outcome.status.as_str() != "pass";
        }
        if failed {
            return Err(UsageError::Message("one or more gates did not pass".into()));
        }
    }
    Ok(())
}

pub(super) fn print_outcome_row(outcome: &crate::gates::GateRunOutcome) {
    out!(
        "{:<20} {:<10} {}{} (tree {})",
        outcome.gate,
        gate_status_label(outcome.status, outcome.failure_class),
        if outcome.cached { "(cached) " } else { "" },
        outcome
            .duration_ms
            .map(|ms| format!("{ms}ms"))
            .unwrap_or_default(),
        short_commit(&outcome.tree_hash),
    );
}

pub(super) fn cache_policy(no_cache: bool) -> crate::CachePolicy {
    if no_cache {
        crate::CachePolicy::Bypass
    } else {
        crate::CachePolicy::Use
    }
}
