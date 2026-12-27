//! Checks a managed tick makes before it runs.

use super::*;

#[cfg(target_os = "macos")]
pub(crate) fn managed_tick_requested() -> bool {
    std::env::var_os(SERVICE_ENV_UUID).is_some()
        || std::env::var_os(SERVICE_ENV_GENERATION).is_some()
}

#[cfg(target_os = "macos")]
pub(crate) fn preflight_managed_tick(snapshot: &crate::Broker) -> io::Result<Option<ManagedTick>> {
    if !managed_tick_requested() {
        return Ok(None);
    }
    let uuid = std::env::var(SERVICE_ENV_UUID)
        .map_err(|_| invalid("managed GC tick is missing its repository UUID"))?;
    let generation = std::env::var(SERVICE_ENV_GENERATION)
        .map_err(|_| invalid("managed GC tick is missing its service generation"))?;
    if !valid_hex_digest(&generation) {
        return Err(invalid("managed GC tick generation marker is invalid"));
    }
    let repository = fs::canonicalize(snapshot.main_root_path())?;
    let common = snapshot
        .repo_handle()
        .git_common_dir()
        .map_err(io::Error::other)?;
    let actual_uuid = crate::store::repository_identity::read_repository_uuid_marker(&common)
        .map_err(io::Error::other)?
        .ok_or_else(|| invalid("managed GC repository UUID marker is missing"))?;
    if actual_uuid != uuid {
        return Err(invalid(
            "managed GC tick repository UUID does not match this checkout",
        ));
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| invalid("managed GC tick has no HOME"))?;
    let home = absolute_directory(&home)?;
    let (plan, bytes) = load(&home, &uuid)?;
    if plan.repository != repository || plan.generation != generation {
        return Err(invalid(
            "managed GC tick repository or generation does not match its plan",
        ));
    }
    let current = executable(&std::env::current_exe()?)?;
    if current != plan.router {
        return Err(invalid(
            "managed GC tick is not running from the pinned router binary",
        ));
    }
    verify_runtime(&plan)?;
    let claim = crate::pr_watch_service_install::claim_installer(&plan.directory, plan.uid)?;
    if load(&home, &uuid)?.1 != bytes {
        return Err(invalid("managed GC service plan changed during preflight"));
    }
    verify_runtime(&plan)?;
    Ok(Some(ManagedTick {
        plan,
        bytes,
        started_at_unix_ms: now_unix_ms()?,
        _claim: Some(claim),
    }))
}

#[cfg(target_os = "macos")]
pub(crate) fn record_managed_tick(
    tick: &ManagedTick,
    report: Option<&crate::ArtifactSweepReport>,
    error: Option<&str>,
) -> io::Result<()> {
    write_last_pass(&tick.plan, tick.started_at_unix_ms, report, error)
}

#[cfg(target_os = "macos")]
pub(super) fn launchctl(
    args: &[String],
) -> io::Result<crate::scheduled_service::launchd::Observation> {
    crate::scheduled_service::launchd::launchctl(args)
}
