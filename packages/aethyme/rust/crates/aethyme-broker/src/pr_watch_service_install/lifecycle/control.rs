//! Starting and stopping the installed service.

use super::*;

#[cfg(target_os = "macos")]
pub(crate) fn control(
    home: &Path,
    uuid: &str,
    action: &str,
    confirmation: Option<&str>,
) -> io::Result<Value> {
    control_with(home, uuid, action, confirmation, launchctl)
}

pub(super) fn control_with(
    home: &Path,
    uuid: &str,
    action: &str,
    confirmation: Option<&str>,
    mut run: impl FnMut(&[String]) -> io::Result<Observation>,
) -> io::Result<Value> {
    if !matches!(action, "status" | "activate" | "deactivate") {
        return Err(invalid("unknown service control"));
    }
    let (plan, bytes, value) = load(home, uuid)?;
    if action != "status" && confirmation != Some(plan.digest.as_str()) {
        return Err(invalid(
            "service control requires the exact installed plan digest",
        ));
    }
    let _claim = if action == "status" {
        None
    } else {
        Some(claim_installer(&plan.directory, plan.uid)?)
    };
    if action != "status" && load(home, uuid)?.1 != bytes {
        return Err(invalid(
            "service installation changed while claiming control",
        ));
    }
    if action == "activate" {
        let fresh = Plan::new(
            &plan.repository,
            uuid,
            &plan.home,
            &plan.broker,
            &plan.python,
            plan.interval_seconds,
            plan.uid,
        )?;
        if serde_json::to_vec(&fresh).map_err(io::Error::other)? != bytes {
            return Err(invalid(
                "service generation is obsolete; review a new plan before activation",
            ));
        }
        for (name, content) in script_contents() {
            if checked_file(&plan.directory.join(name), plan.uid)? != content.as_bytes() {
                return Err(invalid("installed service helper changed"));
            }
        }
    }
    let target = format!("gui/{}/{}", plan.uid, plan.label);
    let args = match action {
        "activate" => vec![
            "bootstrap".into(),
            format!("gui/{}", plan.uid),
            plan.unit_path.to_string_lossy().into_owned(),
        ],
        "deactivate" => vec!["bootout".into(), target],
        _ => vec!["print".into(), target],
    };
    // One call only. Unknown outcomes require observation, never blind retries.
    let observation = run(&args)?;
    let scheduler = match (action, &observation) {
        ("deactivate", Observation::Success) => "unloaded",
        (_, Observation::Success) => "loaded",
        _ => "unknown",
    };
    let result = match observation {
        Observation::Success => "acknowledged",
        Observation::Refused => "refused",
        Observation::Unknown => "unknown",
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_millis();
    let generation = value.get("generation").and_then(Value::as_str);
    Ok(
        json!({"schema":"aethyme.pr-watch-service-control/v1", "action":action,
        "plan_digest":plan.digest,"generation":generation,"scheduler_state":scheduler,
        "operation_result":result,"broker_state":if plan.broker.exists() {"present"} else {"missing"},"last_pass":health(&plan.directory,plan.uid,generation,plan.interval_seconds,u64::try_from(now).unwrap_or(u64::MAX)),
        "provider_polled_by_control":false,"delivery_proven":false}),
    )
}
