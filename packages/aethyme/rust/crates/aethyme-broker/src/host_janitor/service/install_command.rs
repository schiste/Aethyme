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
    let replaced_lost_installation = forget_lost_installation(&plan.home, plan.uid, label_state)?;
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
        "replaced_lost_installation": replaced_lost_installation,
        "scheduler_state": "not_loaded",
        "legacy_service": legacy,
        "next_action": format!("aethyme storage janitor service activate --confirm {}", plan.digest),
    }))
}
