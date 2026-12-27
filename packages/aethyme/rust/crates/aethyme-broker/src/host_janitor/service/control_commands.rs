//! Controlling and rebinding the installed service.

use super::*;

pub(super) fn control(
    home: &Path,
    uid: u32,
    action: &str,
    confirmation: &str,
) -> io::Result<Value> {
    let (plan, bytes) =
        load(home, uid)?.ok_or_else(|| invalid("no janitor service is installed"))?;
    if confirmation != plan.digest {
        return Err(invalid(
            "janitor service control requires the exact installed plan digest",
        ));
    }
    let _claim = crate::pr_watch_service_install::claim_installer(&plan.directory, plan.uid)?;
    if load(home, uid)?.map(|(_, current)| current) != Some(bytes.clone()) {
        return Err(invalid("the janitor service changed while claiming it"));
    }
    match action {
        "activate" | "deactivate" => {
            if action == "activate"
                && crate::gc_sweep_service::runtime_pair(&plan.router)? != runtime_of(&plan)
            {
                return Err(invalid(format!(
                    "the service's runtime is stale; run `{REFRESH_COMMAND}`"
                )));
            }
            write_control(&plan, action, "attempting", "unknown")?;
            let observation = launchctl(&if action == "activate" {
                bootstrap_args(&plan)
            } else {
                bootout_args(&plan)
            })?;
            let state = match (action, &observation) {
                ("activate", Observation::Success) => "loaded",
                ("deactivate", Observation::Success) => "not_loaded",
                _ => "unknown",
            };
            write_control(&plan, action, observation_name(&observation), state)?;
            Ok(json!({
                "schema": CONTROL_SCHEMA,
                "action": action,
                "plan_digest": plan.digest,
                "operation_result": observation_name(&observation),
                "scheduler_state": state,
                "legacy_service": legacy_service_in(home, uid, label_state),
            }))
        }
        "uninstall" => {
            if label_state(uid, &plan.label) != LabelState::NotLoaded {
                return Err(invalid(
                    "janitor service uninstall requires launchd to report it not loaded; deactivate it first",
                ));
            }
            remove_installed(&plan, &bytes)?;
            Ok(json!({
                "schema": CONTROL_SCHEMA,
                "action": "uninstall",
                "plan_digest": plan.digest,
                "installed_files_removed": true,
            }))
        }
        _ => Err(invalid("unknown janitor service control")),
    }
}

/// Rebind an installed service to `fresh`: unload it if loaded, replace the
/// exact old files with the new plan's, reload it if it was loaded.
pub(super) fn rebind(plan: &Plan, bytes: &[u8], fresh: &Plan) -> io::Result<Value> {
    if fresh.generation == plan.generation {
        return Ok(json!({"refreshed": false, "reason": "current", "plan_digest": plan.digest}));
    }
    let claim = crate::pr_watch_service_install::claim_installer(&plan.directory, plan.uid)?;
    let was_loaded = label_state(plan.uid, &plan.label) == LabelState::Loaded;
    if was_loaded && launchctl(&bootout_args(plan))? != Observation::Success {
        return Err(invalid(
            "could not unload the janitor service to refresh it",
        ));
    }
    remove_installed(plan, bytes)?;
    let fresh_bytes = serde_json::to_vec(fresh).map_err(io::Error::other)?;
    crate::pr_watch_service_install::install_exact_files_claimed(
        &fresh.home,
        &fresh.directory,
        &fresh.unit_path,
        fresh.uid,
        &[(PLAN_FILE, fresh_bytes.as_slice())],
        fresh.unit.as_bytes(),
        &claim,
    )?;
    let reloaded = if was_loaded {
        let observation = launchctl(&bootstrap_args(fresh))?;
        write_control(
            fresh,
            "activate",
            observation_name(&observation),
            if observation == Observation::Success {
                "loaded"
            } else {
                "unknown"
            },
        )?;
        Some(observation_name(&observation))
    } else {
        None
    };
    Ok(json!({
        "refreshed": true,
        "previous_digest": plan.digest,
        "plan_digest": fresh.digest,
        "runtime_version": fresh.runtime_version,
        "reloaded": reloaded,
    }))
}
