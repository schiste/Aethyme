//! What `service status` reports.

use super::*;

/// The service's state and the one next step, if any.
pub(super) fn status(home: &Path, uid: u32) -> io::Result<Value> {
    let legacy = legacy_service_in(home, uid, label_state);
    let fresh = current_plan();
    let installed = load(home, uid);
    let state = label_state(uid, LABEL);
    let receipt =
        crate::host_state::default_host_state_dir().map(|host| super::super::receipt::read(&host));
    let (installed_view, next_action) = match &installed {
        Ok(None) => (
            Value::Null,
            Some(match &fresh {
                Ok(plan) => format!(
                    "aethyme storage janitor service install --confirm {}",
                    plan.digest
                ),
                Err(_) => "install an Aethyme release with the managed installer, then `aethyme update`".into(),
            }),
        ),
        Ok(Some((plan, _))) => {
            let runtime_current = crate::gc_sweep_service::runtime_pair(&plan.router)
                .is_ok_and(|runtime| runtime == runtime_of(plan));
            let stale = fresh
                .as_ref()
                .is_ok_and(|fresh| fresh.generation != plan.generation);
            let next = if !runtime_current || stale {
                Some(REFRESH_COMMAND.to_string())
            } else if state != LabelState::Loaded {
                Some(format!(
                    "aethyme storage janitor service activate --confirm {}",
                    plan.digest
                ))
            } else {
                legacy.as_ref().map(|legacy| legacy.next_action.clone())
            };
            let mut view = plan_view(plan);
            view["runtime_state"] = json!(if runtime_current { "verified" } else { "stale_or_unavailable" });
            view["control"] = read_control(plan).unwrap_or(Value::Null);
            (view, next)
        }
        Err(error) => (
            json!({"error": error.to_string()}),
            Some("inspect the janitor service files; deactivate and remove them by hand if they were edited".into()),
        ),
    };
    Ok(json!({
        "schema": CONTROL_SCHEMA,
        "action": "status",
        "label": LABEL,
        "scheduler_state": state_name(state),
        "installed": installed_view,
        "last_tick": receipt.as_ref().and_then(|receipt| receipt.last_tick.clone()),
        "last_routine_unix_ms": receipt.as_ref().and_then(|receipt| receipt.last_routine_unix_ms),
        "last_error": receipt.as_ref().and_then(|receipt| receipt.last_error.clone()),
        "legacy_service": legacy,
        "next_action": next_action,
    }))
}
