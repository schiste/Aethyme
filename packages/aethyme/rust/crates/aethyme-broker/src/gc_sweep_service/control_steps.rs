//! The control steps behind a scheduler action.

use super::*;

pub(super) fn control_with(
    home: &Path,
    uuid: &str,
    action: &str,
    confirmation: Option<&str>,
    mut run: impl FnMut(&[String]) -> io::Result<crate::scheduled_service::launchd::Observation>,
) -> io::Result<Value> {
    use crate::scheduled_service::launchd::Observation;

    if !matches!(action, "status" | "activate" | "deactivate" | "uninstall") {
        return Err(invalid("unknown GC service control"));
    }
    let (plan, bytes) = load(home, uuid)?;
    if action != "status" && confirmation != Some(plan.digest.as_str()) {
        return Err(invalid(
            "GC service state change requires the exact installed plan digest",
        ));
    }
    if action == "uninstall" {
        return uninstall_loaded(&plan, &bytes);
    }
    if action == "status" {
        let observation = run(&["print".into(), format!("gui/{}/{}", plan.uid, plan.label)])?;
        let runtime_state = verify_runtime(&plan)
            .map(|()| "verified")
            .unwrap_or("stale_or_unavailable");
        let control = read_control(&plan)?;
        let last_pass = read_last_pass(&plan)?;
        let last_error = read_bounded_json(&plan.directory.join("last-error.json"), plan.uid);
        let last_refresh = read_bounded_json(&plan.directory.join("last-refresh.json"), plan.uid);
        let binding = runtime_binding(&plan.router, &plan.managed_root);
        let (last_error_at, last_pass_at) = tick_timestamps(&plan.directory, plan.uid);
        let now = now_unix_ms()?;
        let tick = unanswered_tick(&plan.directory, plan.uid, now, tick_process)
            .map(|tick| tick.describe(now));
        // Until the service runs a verified current pair again, say how.
        let refresh_needed = runtime_state != "verified"
            || binding.needs_refresh()
            || tick_refusing(last_error_at, last_pass_at);
        let next_action = status_next_action(
            refresh_needed,
            observation == Observation::Refused,
            || last_acknowledged_scheduler_state(&plan),
            &plan.digest,
        );
        return Ok(json!({
            "schema": CONTROL_SCHEMA,
            "action": "status",
            "plan_digest": plan.digest,
            "generation": plan.generation,
            "scheduler_state": if observation == Observation::Success { "loaded" } else { "unknown" },
            "scheduler_observation": observation_name(&observation),
            "runtime_state": runtime_state,
            "runtime_binding": binding.as_str(),
            "tick_started": read_bounded_json(&plan.directory.join(TICK_STARTED_RECEIPT), plan.uid),
            "unanswered_tick": tick,
            "control": control,
            "last_pass": last_pass,
            "last_error": last_error,
            "last_refresh": last_refresh,
            "next_action": next_action,
            "delivery_proven": false
        }));
    }

    let _claim = crate::pr_watch_service_install::claim_installer(&plan.directory, plan.uid)?;
    if load(home, uuid)?.1 != bytes {
        return Err(invalid(
            "GC service installation changed while claiming control",
        ));
    }
    if action == "activate" {
        let fresh = service_plan()?;
        if !matches_fresh_generation(&fresh, &bytes)? {
            return Err(invalid(
                "GC runtime generation is obsolete; deactivate and uninstall, then review a new plan",
            ));
        }
        verify_runtime(&plan)?;
    }
    let attempt = ControlReceipt {
        schema: CONTROL_SCHEMA.to_string(),
        plan_digest: plan.digest.clone(),
        generation: plan.generation.clone(),
        action: action.to_string(),
        scheduler_state: "unknown".to_string(),
        operation_result: "attempting".to_string(),
        observed_at_unix_ms: now_unix_ms()?,
    };
    write_control(&plan, &attempt)?;
    let target = format!("gui/{}/{}", plan.uid, plan.label);
    let args = if action == "activate" {
        vec![
            "bootstrap".to_string(),
            format!("gui/{}", plan.uid),
            plan.unit_path.to_string_lossy().into_owned(),
        ]
    } else {
        vec!["bootout".to_string(), target]
    };
    let observation = run(&args)?;
    let (scheduler_state, operation_result) = match (action, observation) {
        ("activate", Observation::Success) => ("loaded", "acknowledged"),
        ("deactivate", Observation::Success) => ("unloaded", "acknowledged"),
        (_, Observation::Refused) => ("unknown", "refused"),
        (_, Observation::Unknown) => ("unknown", "unknown"),
        _ => ("unknown", "unknown"),
    };
    let receipt = ControlReceipt {
        schema: CONTROL_SCHEMA.to_string(),
        plan_digest: plan.digest.clone(),
        generation: plan.generation.clone(),
        action: action.to_string(),
        scheduler_state: scheduler_state.to_string(),
        operation_result: operation_result.to_string(),
        observed_at_unix_ms: now_unix_ms()?,
    };
    write_control(&plan, &receipt)?;
    Ok(json!({
        "schema": CONTROL_SCHEMA,
        "action": action,
        "plan_digest": plan.digest,
        "generation": plan.generation,
        "scheduler_state": scheduler_state,
        "operation_result": operation_result,
        "delivery_proven": false
    }))
}

pub(super) fn observation_name(
    observation: &crate::scheduled_service::launchd::Observation,
) -> &'static str {
    use crate::scheduled_service::launchd::Observation;
    match observation {
        Observation::Success => "success",
        Observation::Refused => "refused",
        Observation::Unknown => "unknown",
    }
}
