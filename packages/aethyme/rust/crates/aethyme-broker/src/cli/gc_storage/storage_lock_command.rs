//! The `storage maintenance-lock` command.

use super::*;

pub(super) fn run_storage_maintenance_lock(parsed: Parsed) -> Result<(), UsageError> {
    if parsed.positional.len() != 2 {
        return Err(UsageError::Message(
            "storage maintenance-lock requires exactly one action: `plan` or `apply --confirm <sha256>`".into(),
        ));
    }
    if let Some(flag) = parsed.given_flags.iter().find(|flag| {
        !matches!(
            flag.as_str(),
            "--json" | "--json-output" | "--confirm" | "--no-quiet"
        )
    }) {
        return Err(UsageError::Message(format!(
            "{flag} is not supported by storage maintenance-lock"
        )));
    }
    if parsed
        .given_flags
        .iter()
        .filter(|flag| flag.as_str() == "--confirm")
        .count()
        > 1
    {
        return Err(UsageError::Message(
            "storage maintenance-lock accepts --confirm at most once".into(),
        ));
    }
    if parsed.apply {
        return Err(UsageError::Message(
            "storage maintenance-lock uses explicit `apply --confirm <sha256>`; --apply is not supported".into(),
        ));
    }
    let action = parsed.positional[1].as_str();
    let cwd = std::env::current_dir()
        .map_err(|error| UsageError::Message(format!("cannot resolve cwd: {error}")))?;
    match action {
        "plan" => {
            if parsed.confirm.is_some() {
                return Err(UsageError::Message(
                    "maintenance-lock plan does not accept --confirm".into(),
                ));
            }
            let plan = crate::git_maintenance_lock::plan(&cwd);
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&plan)?);
            } else {
                out!(
                    "Git maintenance-lock recovery plan: {}",
                    if plan.eligible { "eligible" } else { "refused" }
                );
                if let Some(target) = &plan.target {
                    out!("  exact target: {target}");
                }
                if let Some(digest) = &plan.confirmation_sha256 {
                    out!("  confirmation: {digest}");
                }
                for refusal in &plan.refusals {
                    out!("  refusal [{}]: {}", refusal.code, refusal.message);
                }
            }
        }
        "apply" => {
            let confirm = parsed.confirm.as_deref().ok_or_else(|| {
                UsageError::Message("maintenance-lock apply requires --confirm <sha256>".into())
            })?;
            let report = crate::git_maintenance_lock::apply(&cwd, confirm);
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                out!("Git maintenance-lock recovery apply: {:?}", report.status);
                if let Some(target) = &report.target {
                    out!("  exact target: {target}");
                }
                out!("  target unlinked: {}", report.target_unlinked);
                out!("  receipt written: {}", report.receipt_written);
                for refusal in &report.refusals {
                    out!("  refusal [{}]: {}", refusal.code, refusal.message);
                }
                if let Some(next_action) = &report.next_action {
                    out!("  next action: {next_action}");
                }
            }
            if !report.status.is_complete() {
                return Err(UsageError::Message(
                    report.next_action.clone().unwrap_or_else(|| {
                        format!(
                            "maintenance-lock apply did not complete: {:?}",
                            report.status
                        )
                    }),
                ));
            }
        }
        other => {
            return Err(UsageError::Message(format!(
                "unknown maintenance-lock action {other:?}; expected `plan` or `apply`"
            )));
        }
    }
    Ok(())
}
