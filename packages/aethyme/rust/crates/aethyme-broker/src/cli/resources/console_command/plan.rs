//! `console plan`.

use super::*;

pub(super) fn console_plan(checkout: &ConsoleCheckout, parsed: &Parsed) -> Result<(), UsageError> {
    let Some(request) = crate::console_request_with_options(
        &checkout.config,
        &checkout.repository,
        &checkout.worktree_root,
        "plan",
        None,
        parsed.allow_parallel,
    ) else {
        return unmanaged_notice(parsed.json, "plan");
    };
    let coordinator = crate::HostResourceCoordinator::open_read_only_default()?;
    let plan = coordinator.plan(&request)?;
    print_console_plan(
        &plan,
        checkout.config.mode,
        parsed.allow_parallel,
        parsed.json,
    )
}

fn print_console_plan(
    plan: &crate::HostResourcePlan,
    mode: crate::ConsoleMode,
    allow_parallel: bool,
    json: bool,
) -> Result<(), UsageError> {
    if json {
        let mut value = serde_json::to_value(plan)?;
        value["allow_parallel"] = serde_json::Value::Bool(allow_parallel);
        out!("{}", serde_json::to_string_pretty(&value)?);
    } else {
        out!(
            "Console plan ({}) — {} (advisory; run is authoritative)",
            mode.as_str(),
            if plan.available {
                "available"
            } else {
                "blocked"
            }
        );
        for allocation in &plan.proposed {
            out!(
                "  proposed {:<12} {:<14} {}",
                allocation.key,
                allocation.kind,
                allocation.value
            );
        }
        for conflict in &plan.conflicts {
            out!(
                "  conflict {:<12} {}",
                conflict.resource_key,
                conflict.reason
            );
        }
    }
    Ok(())
}
