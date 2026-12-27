//! `broker pr`.

use super::*;

/// `broker pr`.
pub(in super::super) fn run_pr(parsed: Parsed) -> Result<(), UsageError> {
    let action = parsed
        .positional
        .first()
        .map(String::as_str)
        .ok_or(UsageError::Message("pr requires an action: check".into()))?;
    match action {
        "check" => {
            let mut broker = open_broker(parsed.read_only_snapshot)?;
            let report = broker.pr_check(crate::PrCheckOptions {
                target_branch: parsed.target.unwrap_or_else(|| "production".into()),
                pr_number: parsed.pr_number,
                agent_name: parsed.agent.unwrap_or_else(|| "Push2prod".into()),
                dispatch: parsed.dispatch,
                agent_command: parsed.cmd,
                now_ms: now_ms(),
            })?;
            render_pr_check_report(&report, parsed.json)?;
        }
        other => {
            return Err(UsageError::Message(format!(
                "unknown pr action {other:?} — expected check"
            )));
        }
    }
    Ok(())
}
