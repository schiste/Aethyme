//! Drafting a gate configuration.

use super::*;

pub(super) fn gates_draft(parsed: &Parsed) -> Result<(), UsageError> {
    let cwd = std::env::current_dir()
        .map_err(|err| UsageError::Message(format!("cannot resolve cwd: {err}")))?;
    let report = crate::init::draft_gates(&cwd)?;
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        for check in &report.checks {
            out!(
                "{:<8} {}",
                format!("{:?}", check.status).to_lowercase(),
                check.detail
            );
        }
    }
    Ok(())
}
