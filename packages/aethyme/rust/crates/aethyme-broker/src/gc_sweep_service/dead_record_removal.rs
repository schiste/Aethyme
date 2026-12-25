//! Uninstalling a dead record.

use super::*;

/// Finish removing a record that has its plan or its unit but not both,
/// deciding under the installer claim on a record read under it.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(super) fn uninstall_dead_record(
    home: &Path,
    uuid: &str,
    uid: u32,
    confirmation: Option<&str>,
    mut label_state: impl FnMut(u32, &str) -> io::Result<crate::scheduled_service::launchd::LabelState>,
) -> io::Result<Value> {
    let directory = expected_directory(home, uuid);
    let _claim = crate::pr_watch_service_install::claim_service_directory(home, &directory, uid)?;
    let record = read_record(home, uuid, uid)?;
    if !record.exists() || (record.unit_present && record.plan_bytes.is_some()) {
        return Err(invalid(
            "GC service record changed while claiming uninstall; run status again",
        ));
    }
    if confirmation.is_none() || confirmation != record.confirmation_digest() {
        return Err(invalid(
            "GC service uninstall requires the exact recorded plan digest (or, with no plan, the unit file's digest)",
        ));
    }
    let state = label_state(uid, &record.label)?;
    if record.dead_reason(state).is_none() {
        return Err(invalid(
            "GC service record is incomplete but launchd did not confirm the label is unloaded; refusing to remove it",
        ));
    }
    let archive = archive_record(&record)?;
    Ok(json!({
        "schema": CONTROL_SCHEMA,
        "action": "uninstall",
        "plan_digest": record.plan_digest,
        "scheduler_state": "not_loaded",
        "installed_files_removed": true,
        "stale_record_archived_to": archive,
        "delivery_proven": false
    }))
}

/// What `service plan` reports about an existing installation record.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn existing_installation_for(plan: &Plan) -> io::Result<Option<Value>> {
    #[cfg(target_os = "macos")]
    let state = crate::scheduled_service::launchd::label_state;
    #[cfg(not(target_os = "macos"))]
    let state = |_: u32, _: &str| {
        Ok::<_, io::Error>(crate::scheduled_service::launchd::LabelState::Unknown)
    };
    existing_installation_with(plan, state)
}

pub(super) fn existing_installation_with(
    plan: &Plan,
    mut label_state: impl FnMut(u32, &str) -> io::Result<crate::scheduled_service::launchd::LabelState>,
) -> io::Result<Option<Value>> {
    let record = read_record(&plan.home, &plan.repository_uuid, plan.uid)?;
    if !record.exists() {
        return Ok(None);
    }
    let new_bytes = serde_json::to_vec(plan).map_err(io::Error::other)?;
    if record.plan_bytes.as_deref() == Some(new_bytes.as_slice()) {
        return Ok(Some(json!({"same_plan": true})));
    }
    let state = label_state(record.uid, &record.label)?;
    Ok(Some(record.describe(state)))
}
