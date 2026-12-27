//! Reloading an interrupted or finished refresh.

use super::*;

/// The archive an interrupted refresh left the record in, when
/// `last-refresh.json` says so and names a numeric archive of this
/// service's own `archive/` directory (never any other path).
pub(super) fn interrupted_refresh_archive(directory: &Path, uid: u32) -> Option<PathBuf> {
    let refresh = read_bounded_json(&directory.join("last-refresh.json"), uid)?;
    if refresh.get("outcome").and_then(Value::as_str) != Some("refresh_failed_unrestored") {
        return None;
    }
    let named = PathBuf::from(refresh.get("archived_to")?.as_str()?);
    let stamp = named.file_name()?.to_str()?;
    if stamp.parse::<u64>().is_err() {
        return None;
    }
    let archive = directory.join(RECORD_ARCHIVE_DIRECTORY).join(stamp);
    if named != archive || !fs::symlink_metadata(&archive).is_ok_and(|m| m.is_dir()) {
        return None;
    }
    Some(archive)
}

/// Replace a loaded job with the refreshed unit: bootout, then bootstrap,
/// with a control receipt before and after.
pub(super) fn reload_refreshed(
    plan: &Plan,
    run: &mut impl FnMut(&[String]) -> io::Result<crate::scheduled_service::launchd::Observation>,
    out: &mut RefreshOutcome,
) -> io::Result<()> {
    use crate::scheduled_service::launchd::Observation;
    let receipt = |scheduler_state: &str, operation_result: &str| -> io::Result<ControlReceipt> {
        Ok(ControlReceipt {
            schema: CONTROL_SCHEMA.to_string(),
            plan_digest: plan.digest.clone(),
            generation: plan.generation.clone(),
            action: "refresh".to_string(),
            scheduler_state: scheduler_state.to_string(),
            operation_result: operation_result.to_string(),
            observed_at_unix_ms: now_unix_ms()?,
        })
    };
    write_control(plan, &receipt("unknown", "attempting")?)?;
    let bootout = run(&[
        "bootout".to_string(),
        format!("gui/{}/{}", plan.uid, plan.label),
    ])?;
    if bootout != Observation::Success {
        // The old job may still be loaded and still names the old runtime.
        write_control(plan, &receipt("unknown", observation_name(&bootout))?)?;
        out.outcome = "refreshed_reload_unconfirmed";
        out.scheduler_state = "unknown";
        return Ok(());
    }
    // The old job is unloaded: nothing runs the previous runtime any more.
    out.keep_previous_runtime = false;
    let bootstrap = run(&[
        "bootstrap".to_string(),
        format!("gui/{}", plan.uid),
        plan.unit_path.to_string_lossy().into_owned(),
    ])?;
    let (scheduler_state, operation_result, outcome) = match bootstrap {
        Observation::Success => ("loaded", "acknowledged", "refreshed_and_reloaded"),
        Observation::Refused => ("unknown", "refused", "refreshed_bootstrap_unconfirmed"),
        Observation::Unknown => ("unknown", "unknown", "refreshed_bootstrap_unconfirmed"),
    };
    write_control(plan, &receipt(scheduler_state, operation_result)?)?;
    out.scheduler_state = scheduler_state;
    out.outcome = outcome;
    Ok(())
}
