//! Rendering a compiled plan.

use super::{AdvisoryPlans, Failure, Output, PLAN_SCHEMA};
use crate::environments::compile::CompiledEnvironment;
use crate::exit_status;
use serde_json::{Value, json};

/// Plans come from the coordinator itself, never recomputed here. When host
/// state does not exist yet the plan is unknown, not "available".
pub(super) fn advisory_plans(compiled: &CompiledEnvironment) -> Result<AdvisoryPlans, Failure> {
    let reservation = compiled.reservation_request(None, 0);
    let capacity = compiled.capacity_request(None, 0);
    let path = crate::resources::default_host_resource_db_path().map_err(|error| Failure {
        code: "host_state_unavailable",
        message: error.to_string(),
        next_action: "set AETHYME_HOST_STATE_DIR or HOME".into(),
        exit: exit_status::ENVIRONMENT,
    })?;
    if !path.exists() {
        return Ok(AdvisoryPlans {
            reservation: Value::Null,
            capacity: capacity.as_ref().map(|_| Value::Null),
            host_state: "absent",
        });
    }
    let coordinator =
        crate::resources::HostResourceCoordinator::open_read_only(&path).map_err(|error| {
            Failure {
                code: "host_state_unavailable",
                message: error.to_string(),
                next_action: "inspect with `aethyme broker advanced resources list`".into(),
                exit: exit_status::ENVIRONMENT,
            }
        })?;
    let plan = |request| {
        coordinator
            .plan(request)
            .map(|plan| serde_json::to_value(plan).unwrap_or_default())
            .map_err(|error| Failure {
                code: "invalid_request",
                message: error.to_string(),
                next_action: "report this: a validated profile compiled to an invalid request"
                    .into(),
                exit: exit_status::FAILED,
            })
    };
    Ok(AdvisoryPlans {
        reservation: plan(&reservation)?,
        capacity: capacity.as_ref().map(plan).transpose()?,
        host_state: "present",
    })
}

pub(super) fn render_plan(compiled: &CompiledEnvironment, plans: AdvisoryPlans) -> Output {
    let components: Vec<Value> = compiled
        .components
        .iter()
        .map(|component| {
            json!({
                "name": component.name,
                "runtime": component.runtime,
                "depends_on": component.depends_on,
                "port_key": component.port_key,
                "extra_port_keys": component.extra_port_keys,
                "routed": component.routed,
                "variables": compiled.variable_names(component),
            })
        })
        .collect();
    let reservation = compiled.reservation_request(None, 0);
    let capacity = compiled.capacity_request(None, 0);
    let value = json!({
        "schema": PLAN_SCHEMA,
        "env_id": compiled.env_id,
        "profile": compiled.profile,
        "rank": compiled.rank,
        "units": compiled.units,
        "pool": compiled.pool,
        "idle_seconds": compiled.idle_seconds,
        "snapshot_digest": compiled.digest,
        "source": compiled.source,
        "start_order": compiled.components.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
        "components": components,
        "host_state": plans.host_state,
        "requests": {
            "reservation": reservation,
            "capacity": capacity,
        },
        "plans": {
            "reservation": plans.reservation,
            "capacity": plans.capacity,
        },
    });
    let mut text = format!(
        "environment {} (profile {}, rank {}, {} unit{})\n",
        compiled.env_id,
        compiled.profile,
        compiled.rank,
        compiled.units,
        if compiled.units == 1 { "" } else { "s" }
    );
    if let Some(pool) = &compiled.pool {
        text.push_str(&format!(
            "  pool: {} ({:?} scope, limit {}, lease pool {})\n",
            pool.name, pool.scope, pool.limit, pool.lease_pool
        ));
    }
    text.push_str(&format!("  snapshot: {}\n", compiled.digest));
    text.push_str("  start order:\n");
    for component in &compiled.components {
        text.push_str(&format!(
            "    {} ({}){}{}\n",
            component.name,
            component.runtime.as_str(),
            component
                .port_key
                .as_ref()
                .map(|key| format!(", port {key}"))
                .unwrap_or_default(),
            if component.depends_on.is_empty() {
                String::new()
            } else {
                format!(", after {}", component.depends_on.join(", "))
            }
        ));
    }
    match plans.host_state {
        "absent" => text.push_str(
            "  host plan: unknown (no host resource state yet; nothing has been reserved on this host)\n",
        ),
        _ => {
            text.push_str(&format!("  reservation: {}\n", summarize(&plans.reservation)));
            if let Some(capacity) = &plans.capacity {
                text.push_str(&format!("  capacity: {}\n", summarize(capacity)));
            }
        }
    }
    (value, text, exit_status::SUCCESS)
}

fn summarize(plan: &Value) -> String {
    let available = plan["available"].as_bool().unwrap_or(false);
    let proposed: Vec<String> = plan["proposed"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|allocation| {
            format!(
                "{}={}",
                allocation["key"].as_str().unwrap_or("?"),
                allocation["value"].as_str().unwrap_or("?")
            )
        })
        .collect();
    let conflicts: Vec<String> = plan["conflicts"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|conflict| {
            format!(
                "{} {}: {}",
                conflict["resource_key"].as_str().unwrap_or("?"),
                conflict["code"].as_str().unwrap_or("?"),
                conflict["reason"].as_str().unwrap_or("?")
            )
        })
        .collect();
    if available {
        format!("available ({})", proposed.join(", "))
    } else {
        format!("blocked ({})", conflicts.join("; "))
    }
}
