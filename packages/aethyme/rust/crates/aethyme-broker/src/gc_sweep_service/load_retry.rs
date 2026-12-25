//! Retrying a load the scheduler did not confirm.

use super::*;

/// `gc service status` retries the bootstrap of a service whose last
/// activation or refresh was never confirmed, under the same proofs as the
/// automatic refresh (marker uuid, verified plan and unit, this repository,
/// runtime present) and only when launchd says the label is not loaded.
pub(super) fn retry_unconfirmed_load_with(
    home: &Path,
    uuid: &str,
    marker_uuid: &str,
    repository: &Path,
    mut label_state: impl FnMut(u32, &str) -> io::Result<crate::scheduled_service::launchd::LabelState>,
    mut run: impl FnMut(&[String]) -> io::Result<crate::scheduled_service::launchd::Observation>,
) -> io::Result<Option<Value>> {
    use crate::scheduled_service::launchd::{LabelState, Observation};
    if uuid != marker_uuid {
        return Ok(None);
    }
    let Ok((plan, bytes)) = load(home, uuid) else {
        return Ok(None);
    };
    if plan.repository != repository || !plan.router.exists() {
        return Ok(None);
    }
    if !read_control(&plan)
        .ok()
        .flatten()
        .is_some_and(|control| load_unconfirmed(&control))
    {
        return Ok(None);
    }
    let _span = crate::phase_telemetry::span("gc_service_load_retry");
    let _claim = crate::pr_watch_service_install::claim_installer(&plan.directory, plan.uid)?;
    if load(home, uuid)?.1 != bytes {
        return Err(invalid(
            "GC service installation changed while claiming a retry",
        ));
    }
    let state = label_state(plan.uid, &plan.label).unwrap_or(LabelState::Unknown);
    let receipt = |scheduler_state: &str, operation_result: &str| -> io::Result<ControlReceipt> {
        Ok(ControlReceipt {
            schema: CONTROL_SCHEMA.to_string(),
            plan_digest: plan.digest.clone(),
            generation: plan.generation.clone(),
            action: "activate".to_string(),
            scheduler_state: scheduler_state.to_string(),
            operation_result: operation_result.to_string(),
            observed_at_unix_ms: now_unix_ms()?,
        })
    };
    match state {
        LabelState::Unknown => {
            return Ok(Some(
                json!({"retried": false, "scheduler_state": "unknown"}),
            ));
        }
        LabelState::Loaded => {
            // Loaded after all: record the observation so the advice clears.
            write_control(&plan, &receipt("loaded", "observed_loaded")?)?;
            return Ok(Some(json!({"retried": false, "scheduler_state": "loaded"})));
        }
        LabelState::NotLoaded => {}
    }
    write_control(&plan, &receipt("unknown", "attempting")?)?;
    let observation = run(&[
        "bootstrap".to_string(),
        format!("gui/{}", plan.uid),
        plan.unit_path.to_string_lossy().into_owned(),
    ])?;
    let (scheduler_state, operation_result) = match observation {
        Observation::Success => ("loaded", "acknowledged"),
        Observation::Refused => ("unknown", "refused"),
        Observation::Unknown => ("unknown", "unknown"),
    };
    write_control(&plan, &receipt(scheduler_state, operation_result)?)?;
    crate::phase_telemetry::add("gc_service_load_retried", Duration::ZERO);
    Ok(Some(json!({
        "retried": true,
        "scheduler_state": scheduler_state,
        "operation_result": operation_result
    })))
}
