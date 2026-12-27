//! Replacing or controlling a dead record.

use super::*;

/// Install `plan`, first archiving a different recorded installation when
/// it is provably dead; a live or undecidable one keeps the refusal.
pub(super) fn install_replacing_dead_record(
    plan: &Plan,
    mut label_state: impl FnMut(u32, &str) -> io::Result<crate::scheduled_service::launchd::LabelState>,
) -> io::Result<(Vec<PathBuf>, Option<PathBuf>)> {
    let new_bytes = serde_json::to_vec(plan).map_err(io::Error::other)?;
    // Decide under the installer claim, so a concurrent install cannot
    // judge this record dead and archive what this one just published.
    let claim = crate::pr_watch_service_install::claim_service_directory(
        &plan.home,
        &plan.directory,
        plan.uid,
    )?;
    let record = read_record(&plan.home, &plan.repository_uuid, plan.uid)?;
    let differs = record
        .plan_bytes
        .as_deref()
        .is_some_and(|bytes| bytes != new_bytes)
        || (record.unit_present
            && fs::read(&record.unit_path).ok().as_deref() != Some(plan.unit.as_bytes()));
    let archived = if record.exists() && differs {
        let state = label_state(record.uid, &record.label)?;
        match record.dead_reason(state) {
            Some(_) => Some(archive_record(&record)?),
            None => {
                return Err(invalid(match state {
                    crate::scheduled_service::launchd::LabelState::Loaded => {
                        "a different GC service is loaded; deactivate and uninstall it before installing a new plan"
                    }
                    crate::scheduled_service::launchd::LabelState::Unknown => {
                        "a different GC service installation is recorded and launchd could not say whether it is loaded; refusing to replace it"
                    }
                    crate::scheduled_service::launchd::LabelState::NotLoaded => {
                        "a different GC service installation is recorded with its unit and runtime in place; uninstall it before installing a new plan"
                    }
                }));
            }
        }
    } else {
        None
    };
    let bytes = serde_json::to_vec(plan).map_err(io::Error::other)?;
    let created = crate::pr_watch_service_install::install_exact_files_claimed(
        &plan.home,
        &plan.directory,
        &plan.unit_path,
        plan.uid,
        &[("plan.json", bytes.as_slice())],
        plan.unit.as_bytes(),
        &claim,
    )?;
    Ok((created, archived))
}

/// `service status` and `uninstall` for a record whose unit file is gone:
/// report it, or finish removing it when it is provably dead.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(super) fn control_dead_record(
    home: &Path,
    uuid: &str,
    action: &str,
    confirmation: Option<&str>,
    mut label_state: impl FnMut(u32, &str) -> io::Result<crate::scheduled_service::launchd::LabelState>,
) -> io::Result<Option<Value>> {
    // SAFETY: geteuid has no preconditions and reads this process's effective user ID.
    let uid = unsafe { libc::geteuid() };
    let record = read_record(home, uuid, uid)?;
    if !record.exists() {
        // A refresh that could not restore the record leaves it archived.
        return Ok(
            (action == "status")
                .then(|| interrupted_refresh_archive(&record.directory, uid))
                .flatten()
                .map(|archive| {
                    json!({
                        "schema": CONTROL_SCHEMA,
                        "action": "status",
                        "installation_state": "refresh_interrupted",
                        "archived_record": archive,
                        "last_refresh": read_bounded_json(&record.directory.join("last-refresh.json"), uid),
                        "next_action": REFRESH_COMMAND,
                        "delivery_proven": false
                    })
                }),
        );
    }
    if record.unit_present && record.plan_bytes.is_some() {
        return Ok(None);
    }
    if action == "uninstall" {
        return uninstall_dead_record(home, uuid, uid, confirmation, label_state).map(Some);
    }
    let state = label_state(uid, &record.label)?;
    match action {
        "status" => Ok(Some(json!({
            "schema": CONTROL_SCHEMA,
            "action": "status",
            "installation_state": "stale_record",
            "plan_digest": record.plan_digest,
            "record": record.describe(state),
            "delivery_proven": false
        }))),
        _ => Ok(None),
    }
}
