//! The host resource pressure report.

use super::*;

pub(super) fn resources_pressure(parsed: &Parsed) -> Result<(), UsageError> {
    if parsed.positional.len() != 1 {
        return Err(UsageError::Message(
            "resources pressure takes no positional arguments".into(),
        ));
    }
    let reclaim = reclaim_options(parsed)?;
    let report = open_broker(true)?.resource_pressure_report_with(reclaim)?;
    // Both modes retain explicit null/omission semantics and scope.
    out!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}

fn reclaim_options(
    parsed: &Parsed,
) -> Result<Option<crate::mcp_processes::ReclaimOptions>, UsageError> {
    Ok(match (parsed.reclaim_mcp, parsed.idle_hours) {
        (true, Some(idle_hours)) => Some(crate::mcp_processes::ReclaimOptions {
            idle_hours,
            apply: parsed.apply,
        }),
        (true, None) => {
            return Err(UsageError::Message(
                "resources pressure --reclaim-mcp requires --idle-hours <n>".into(),
            ));
        }
        (false, idle) if idle.is_some() || parsed.apply => {
            return Err(UsageError::Message(
                "--idle-hours and --apply apply only with --reclaim-mcp".into(),
            ));
        }
        (false, _) => None,
    })
}
