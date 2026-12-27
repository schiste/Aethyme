//! Uninstalling a loaded service.

use super::*;

pub(super) fn uninstall_loaded(plan: &Plan, bytes: &[u8]) -> io::Result<Value> {
    let _claim = crate::pr_watch_service_install::claim_installer(&plan.directory, plan.uid)?;
    if load(&plan.home, &plan.repository_uuid)?.1 != bytes {
        return Err(invalid(
            "GC service installation changed while claiming uninstall",
        ));
    }
    let control = read_control(plan)?.ok_or_else(|| {
        invalid("GC service uninstall requires a successful deactivate operation first")
    })?;
    if control.action != "deactivate"
        || control.scheduler_state != "unloaded"
        || control.operation_result != "acknowledged"
    {
        return Err(invalid(
            "GC service uninstall requires proof of successful deactivation",
        ));
    }
    let _previous_pass = read_last_pass(plan)?;
    let _previous_control = read_control(plan)?;
    let files = [
        plan.unit_path.clone(),
        plan.directory.join("plan.json"),
        plan.receipt_path.clone(),
        plan.directory.join("control.json"),
    ];
    for path in &files {
        match fs::symlink_metadata(path) {
            Ok(metadata) if metadata.is_file() => fs::remove_file(path)?,
            Ok(_) => return Err(invalid("GC service uninstall found a non-file owned path")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        if let Some(parent) = path.parent() {
            fs::File::open(parent)?.sync_all()?;
        }
    }
    Ok(json!({
        "schema": CONTROL_SCHEMA,
        "action": "uninstall",
        "plan_digest": plan.digest,
        "generation": plan.generation,
        "scheduler_state": "unloaded",
        "installed_files_removed": true,
        "delivery_proven": false
    }))
}
