#[cfg(any(target_os = "macos", test))]
use super::*;

#[cfg(any(target_os = "macos", test))]
pub(crate) fn status_with(plan: &Plan, run: Runner<'_>) -> io::Result<Status> {
    let _span = crate::phase_telemetry::span("mcp_hub_service_status");
    let installed = fs::symlink_metadata(&plan.unit_path).is_ok();
    Ok(Status {
        unit_path: plan.unit_path.clone(),
        installed,
        current: installed && unit_is_current(plan)?,
        loaded: loaded(plan, run),
    })
}

/// Write the unit and bootstrap it, replacing a loaded older one. Returns
/// whether it was already current and loaded (nothing changed).
#[cfg(any(target_os = "macos", test))]
pub(crate) fn install_with(plan: &Plan, run: Runner<'_>) -> io::Result<bool> {
    use std::io::Write as _;
    use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
    let _span = crate::phase_telemetry::span("mcp_hub_service_install");
    if unit_is_identical(plan)? && loaded(plan, run) == Some(true) {
        return Ok(true);
    }
    let unit_directory = plan
        .unit_path
        .parent()
        .ok_or_else(|| invalid("the unit path has no directory"))?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o755)
        .create(unit_directory)?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&plan.directory)?;
    let partial = unit_directory.join(format!(".{LABEL}.plist.partial"));
    {
        let mut file = fs::File::create(&partial)?;
        file.write_all(render_unit(plan)?.as_bytes())?;
        file.set_permissions(fs::Permissions::from_mode(0o644))?;
        file.sync_all()?;
    }
    fs::rename(&partial, &plan.unit_path)?;
    if loaded(plan, run) == Some(true) {
        // A loaded job keeps its old definition until it is booted out.
        run(&["bootout".to_string(), target(plan)])?;
    }
    match run(&[
        "bootstrap".to_string(),
        domain(plan),
        text(&plan.unit_path)?.to_string(),
    ])? {
        Observation::Success => Ok(false),
        Observation::Refused => Err(invalid(
            "launchd refused to bootstrap the unit; run `launchctl print gui/<uid>` to see why",
        )),
        Observation::Unknown => Err(invalid(
            "launchd did not answer the bootstrap in time; run `status` to see where it stands",
        )),
    }
}

/// Boot the agent out and remove its unit. Returns whether anything was
/// there.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn uninstall_with(plan: &Plan, run: Runner<'_>) -> io::Result<bool> {
    let _span = crate::phase_telemetry::span("mcp_hub_service_uninstall");
    let was_loaded = loaded(plan, run) == Some(true);
    if was_loaded {
        match run(&["bootout".to_string(), target(plan)])? {
            Observation::Success => {}
            _ => {
                return Err(invalid(
                    "launchd did not boot the agent out; the unit file is left in place",
                ));
            }
        }
    }
    let existed = match fs::remove_file(&plan.unit_path) {
        Ok(()) => true,
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(error),
    };
    Ok(was_loaded || existed)
}
