//! `deliveries resolve-tab`: which tab runs a session.

use super::*;

pub(super) fn resolve_tab(broker: &mut crate::Broker, parsed: &Parsed) -> Result<(), UsageError> {
    let session_id = parsed.session.ok_or_else(|| {
        UsageError::Message("deliveries resolve-tab requires --session <id>".into())
    })?;
    let session = broker.store().session(session_id)?;
    let tabs = read_tab_snapshot(parsed.tabs_file.as_deref())?;
    let outcome = crate::resolve_session_tab(&tabs, &session.worktree_path, &session.branch);
    let resolved_tab_id = outcome.as_ref().ok().map(|found| found.tab_id.as_str());
    record_tab_context(broker, session.id, &tabs, resolved_tab_id)?;
    print_resolution(session_id, &outcome, parsed.json)?;
    if outcome.is_err() {
        std::process::exit(2);
    }
    Ok(())
}

fn print_resolution(
    session_id: i64,
    outcome: &Result<crate::Chau7Resolution, crate::Chau7ResolutionRefusal>,
    json: bool,
) -> Result<(), UsageError> {
    if json {
        let body = match outcome {
            Ok(resolution) => serde_json::json!({"resolved": resolution}),
            Err(refusal) => serde_json::json!({"refused": refusal}),
        };
        out!("{}", serde_json::to_string_pretty(&body)?);
    } else {
        match outcome {
            Ok(resolution) => out!(
                "session {} -> {} ({:?}{})",
                session_id,
                resolution.tab_id,
                resolution.readiness,
                if resolution.mcp_controlled {
                    ", mcp-controlled"
                } else {
                    ""
                }
            ),
            Err(refusal) => out!("refused: {refusal:?}"),
        }
    }
    Ok(())
}
