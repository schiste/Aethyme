//! Advisory answers about a request, without acquiring it.

use super::*;

pub(super) fn plan_request(
    parsed: &Parsed,
    request: &crate::HostResourceRequest,
) -> Result<(), UsageError> {
    let coordinator = crate::HostResourceCoordinator::open_read_only_default()?;
    let plan = coordinator.plan(request)?;
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&plan)?);
    } else {
        print_plan(&plan);
    }
    Ok(())
}

fn print_plan(plan: &crate::HostResourcePlan) {
    out!(
        "Request {} — {} (advisory; acquire is authoritative)",
        plan.request_id,
        if plan.available {
            "available"
        } else {
            "blocked"
        }
    );
    for allocation in &plan.proposed {
        out!(
            "  proposed {:<20} {:<14} {}",
            allocation.key,
            allocation.kind,
            allocation.value
        );
    }
    for conflict in &plan.conflicts {
        out!(
            "  conflict {:<20} {}",
            conflict.resource_key,
            conflict.reason
        );
    }
}

pub(super) fn explain_request(
    parsed: &Parsed,
    request: &crate::HostResourceRequest,
) -> Result<(), UsageError> {
    let coordinator = crate::HostResourceCoordinator::open_read_only_default()?;
    let explanation = coordinator.explain(request)?;
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&explanation)?);
    } else {
        render_host_resource_explanation(&explanation);
    }
    Ok(())
}
