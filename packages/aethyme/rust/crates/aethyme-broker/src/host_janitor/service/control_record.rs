//! The control record of the service.

use super::*;

pub(super) fn write_control(
    plan: &Plan,
    action: &str,
    outcome: &str,
    state: &str,
) -> io::Result<()> {
    let bytes = serde_json::to_vec(&json!({
        "schema": CONTROL_SCHEMA,
        "plan_digest": plan.digest,
        "generation": plan.generation,
        "action": action,
        "operation_result": outcome,
        "scheduler_state": state,
        "observed_at_unix_ms": crate::storage_ledger::now_ms(),
    }))
    .map_err(io::Error::other)?;
    let target = plan.directory.join(CONTROL_FILE);
    crate::atomic_file::with_synced_temporary(&target, &bytes, |temporary| {
        std::fs::rename(temporary, &target)
    })?;
    std::fs::File::open(&plan.directory)?.sync_all()
}

pub(super) fn read_control(plan: &Plan) -> Option<Value> {
    let (bytes, _) =
        crate::pr_watch_service_install::existing(&plan.directory.join(CONTROL_FILE), plan.uid)
            .ok()??;
    serde_json::from_slice(&bytes).ok()
}

pub(super) fn plan_view(plan: &Plan) -> Value {
    json!({
        "label": plan.label,
        "plan_digest": plan.digest,
        "generation": plan.generation,
        "runtime_version": plan.runtime_version,
        "router": plan.router,
        "interval_seconds": plan.interval_seconds,
        "unit_path": plan.unit_path,
        "directory": plan.directory,
    })
}
