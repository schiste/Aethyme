//! The adapter behind Git's pre-push hook.

use super::*;

pub(super) fn gates_pre_push(parsed: &Parsed) -> Result<(), UsageError> {
    if parsed.session.is_some() || parsed.all {
        return Err(UsageError::Message(
            "gates pre-push does not take --session or --all; it always validates the complete pushed tree".into(),
        ));
    }
    let remote = parsed.positional.get(1).ok_or(UsageError::Message(
        "gates pre-push requires Git's <remote-name> argument".into(),
    ))?;
    if parsed.positional.len() > 3 {
        return Err(UsageError::Message(
            "gates pre-push takes only Git's <remote-name> and optional <remote-url> arguments"
                .into(),
        ));
    }
    let hook_input = read_hook_input()?;
    let cwd = std::env::current_dir()
        .map_err(|error| UsageError::Message(format!("cannot resolve cwd: {error}")))?;
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    let report =
        broker.run_pre_push_gates(&cwd, remote, &hook_input, cache_policy(parsed.no_cache))?;
    print_pre_push_report(&report, parsed.json)?;
    if report
        .gate_outcomes
        .iter()
        .any(|outcome| outcome.status != crate::GateStatus::Pass)
    {
        return Err(UsageError::Message(
            "one or more pre-push gates did not pass; failed gate names and bounded output are shown above".into(),
        ));
    }
    Ok(())
}

fn read_hook_input() -> Result<String, UsageError> {
    let mut hook_input = String::new();
    std::io::stdin()
        .read_to_string(&mut hook_input)
        .map_err(|error| UsageError::Message(format!("cannot read pre-push stdin: {error}")))?;
    Ok(hook_input)
}

fn print_pre_push_report(report: &crate::PrePushReport, json: bool) -> Result<(), UsageError> {
    if json {
        out!("{}", serde_json::to_string_pretty(report)?);
    } else if report.plan.pushed_sha.is_none() {
        out!("Pre-push: deletion-only update; no content gates required.");
    } else {
        for outcome in &report.gate_outcomes {
            print_outcome_row(outcome);
            render_gate_failure_tail(outcome);
        }
        out!(
            "Pre-push: verified {} for {} ref update(s) to {}.",
            short_commit(report.plan.pushed_sha.as_deref().unwrap_or_default()),
            report.plan.updates.len(),
            report.plan.remote,
        );
    }
    Ok(())
}
