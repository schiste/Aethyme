//! The steps of a refresh.

use super::*;

pub(super) fn refresh_steps(
    home: &Path,
    uuid: &str,
    uid: u32,
    runtime: Result<&RuntimePair, &str>,
    label_state: &mut impl FnMut(u32, &str) -> io::Result<crate::scheduled_service::launchd::LabelState>,
    run: &mut impl FnMut(&[String]) -> io::Result<crate::scheduled_service::launchd::Observation>,
    out: &mut RefreshOutcome,
) -> io::Result<()> {
    use crate::scheduled_service::launchd::LabelState;
    crate::store::repository_identity::validate_uuid_v4(uuid).map_err(io::Error::other)?;
    let directory = expected_directory(home, uuid);
    if !read_record(home, uuid, uid)?.exists() {
        // A refresh that could neither publish nor put the old record back
        // left it in its archive: put it back first, then refresh it.
        let Some(archive) = interrupted_refresh_archive(&directory, uid) else {
            out.outcome = "not_installed";
            out.keep_previous_runtime = false;
            return Ok(());
        };
        let _claim =
            crate::pr_watch_service_install::claim_service_directory(home, &directory, uid)?;
        if read_record(home, uuid, uid)?.exists() {
            return Err(invalid("GC service record changed while claiming refresh"));
        }
        let unit_path = home
            .join(UNIT_DIRECTORY)
            .join(format!("com.aethyme.gc-sweep.{uuid}.plist"));
        restore_record(&archive, &directory, &unit_path, None)?;
    }
    let claim = crate::pr_watch_service_install::claim_service_directory(home, &directory, uid)?;
    out.outcome = "not_verifiable";
    let (plan, bytes) = load(home, uuid)?;
    out.previous_plan_digest = Some(plan.digest.clone());
    out.previous_runtime_version = Some(plan.runtime_version.clone());
    let record = read_record(home, uuid, uid)?;
    if record.plan_bytes.as_deref() != Some(bytes.as_slice()) || !record.unit_present {
        return Err(invalid("GC service record changed while claiming refresh"));
    }
    if let Ok(runtime) = runtime
        && plan.router == runtime.router
        && plan.router_sha256 == runtime.router_sha256
        && plan.engine_sha256 == runtime.engine_sha256
        && !unit_template_outdated(&plan)
    {
        out.outcome = "already_current";
        out.keep_previous_runtime = false;
        out.scheduler_state = "unchanged";
        out.plan_digest = Some(plan.digest.clone());
        out.runtime_version = Some(plan.runtime_version.clone());
        return Ok(());
    }
    // A probe that could not run proves nothing either way.
    let state = label_state(uid, &plan.label).unwrap_or_else(|error| {
        out.error = Some(bounded_error(&error.to_string()));
        LabelState::Unknown
    });
    out.scheduler_state = label_state_name(state);
    if state == LabelState::Unknown {
        // No proof either way: record the attempt and change nothing.
        out.outcome = "label_state_unknown";
        return Ok(());
    }
    out.outcome = "refresh_failed";
    out.keep_previous_runtime = state == LabelState::Loaded;
    let runtime = runtime.map_err(invalid)?;
    let fresh = Plan::from_runtime(&plan.repository, uuid, &plan.home, uid, runtime)?;
    out.plan_digest = Some(fresh.digest.clone());
    out.runtime_version = Some(fresh.runtime_version.clone());
    let archive = archive_record(&record)?;
    out.archived_to = Some(archive.clone());
    publish_or_restore(&fresh, &record, &archive, &claim, restore_record, out)?;
    if state == LabelState::NotLoaded {
        out.outcome = "refreshed_not_loaded";
        return Ok(());
    }
    reload_refreshed(&fresh, run, out)
}

/// Publish the refreshed plan and unit; when that fails, put the archived
/// record back exactly so a failed refresh never leaves the service with no
/// record at all. If even that fails, `last-refresh.json` says so and names
/// the archive, and `refresh` (which `status` advises) restores it first.
pub(super) fn publish_or_restore(
    fresh: &Plan,
    record: &InstallationRecord,
    archive: &Path,
    claim: &crate::file_lock::ExclusiveFileLock,
    restore: impl FnOnce(&Path, &Path, &Path, Option<(&[u8], &[u8])>) -> io::Result<()>,
    out: &mut RefreshOutcome,
) -> io::Result<()> {
    let fresh_bytes = serde_json::to_vec(fresh).map_err(io::Error::other)?;
    let Err(publish) = crate::pr_watch_service_install::install_exact_files_claimed(
        &fresh.home,
        &fresh.directory,
        &fresh.unit_path,
        fresh.uid,
        &[("plan.json", fresh_bytes.as_slice())],
        fresh.unit.as_bytes(),
        claim,
    ) else {
        return Ok(());
    };
    match restore(
        archive,
        &record.directory,
        &record.unit_path,
        Some((fresh_bytes.as_slice(), fresh.unit.as_bytes())),
    ) {
        Ok(()) => {
            out.outcome = "refresh_failed_restored";
            out.archived_to = None;
            Err(publish)
        }
        Err(restore) => {
            out.outcome = "refresh_failed_unrestored";
            Err(invalid(format!(
                "publishing the refreshed service failed ({publish}) and restoring the previous record failed ({restore})"
            )))
        }
    }
}
