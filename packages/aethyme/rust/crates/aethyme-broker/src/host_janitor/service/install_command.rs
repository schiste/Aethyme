//! Installing the service.

use super::*;

pub(super) fn install(confirmation: &str) -> io::Result<Value> {
    let plan = current_plan()?;
    if confirmation != plan.digest {
        return Err(invalid(
            "janitor service install requires the exact digest of the current plan \
             (`aethyme storage janitor service plan`)",
        ));
    }
    if let Some((installed, _)) = load(&plan.home, plan.uid)?
        && installed.digest != plan.digest
    {
        return Err(invalid(format!(
            "another janitor service plan is installed; run `{REFRESH_COMMAND}`"
        )));
    }
    let created = install_files(&plan)?;
    let legacy = legacy_service_in(&plan.home, plan.uid, label_state);
    Ok(json!({
        "schema": CONTROL_SCHEMA,
        "action": "install",
        "installed": plan_view(&plan),
        "created": created,
        "scheduler_state": "not_loaded",
        "legacy_service": legacy,
        "next_action": format!("aethyme storage janitor service activate --confirm {}", plan.digest),
    }))
}
