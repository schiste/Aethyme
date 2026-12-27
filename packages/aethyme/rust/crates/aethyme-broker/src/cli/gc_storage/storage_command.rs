//! The `storage` command.

use super::*;

/// `broker storage`.
pub(in super::super) fn run_storage(parsed: Parsed) -> Result<(), UsageError> {
    if parsed.positional.first().map(String::as_str) == Some("maintenance-lock") {
        return run_storage_maintenance_lock(parsed);
    }
    if parsed.positional.first().map(String::as_str) == Some("identity") {
        return run_storage_identity(parsed);
    }
    let action = parsed.positional.first().map(String::as_str);
    if parsed.positional.len() > 1 {
        return Err(UsageError::Message(
            "storage accepts at most one action: `plan`, `apply --confirm <sha256>` or `attribute [--apply]`".into(),
        ));
    }
    let cwd = std::env::current_dir()
        .map_err(|error| UsageError::Message(format!("cannot resolve cwd: {error}")))?;
    match action {
        None | Some("plan") => {
            if parsed.confirm.is_some() {
                return Err(UsageError::Message(
                    "storage plan does not accept --confirm; review its emitted digest".into(),
                ));
            }
            let plan = crate::storage_plan(&cwd)?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&plan)?);
            } else {
                render_storage_plan(&plan, parsed.detail);
            }
        }
        Some("apply") => {
            let confirm = parsed.confirm.as_deref().ok_or_else(|| {
                UsageError::Message("storage apply requires --confirm <sha256>".into())
            })?;
            let report = crate::storage_apply(&cwd, confirm)?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                render_storage_apply(&report);
            }
            if !report.complete {
                return Err(UsageError::Message(report.recovery_action.unwrap_or_else(
                    || "review a new plan with `aethyme broker gc storage plan`".into(),
                )));
            }
        }
        Some("attribute") => {
            if parsed.confirm.is_some() {
                return Err(UsageError::Message(
                    "storage attribute does not take --confirm; it writes only ownership markers it can prove, with --apply".into(),
                ));
            }
            let report = crate::storage_attribute(&cwd, parsed.apply)?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                render_storage_attribution(&report);
            }
        }
        Some(other) => {
            return Err(UsageError::Message(format!(
                "unknown storage action {other:?}; expected `plan`, `apply` or `attribute`"
            )));
        }
    }
    Ok(())
}
