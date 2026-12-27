//! Installing the service's files.

use super::*;

pub(crate) fn install(plan: &Plan, confirmation: &str) -> io::Result<Vec<PathBuf>> {
    if confirmation != plan.digest {
        return Err(invalid("GC service install requires the exact plan digest"));
    }
    let fresh = service_plan()?;
    let installed_bytes = serde_json::to_vec(plan).map_err(io::Error::other)?;
    if !matches_fresh_generation(&fresh, &installed_bytes)? {
        return Err(invalid(
            "GC service plan changed; recompute and review it before installation",
        ));
    }
    #[cfg(target_os = "macos")]
    let state = crate::scheduled_service::launchd::label_state;
    #[cfg(not(target_os = "macos"))]
    let state = |_: u32, _: &str| {
        Ok::<_, io::Error>(crate::scheduled_service::launchd::LabelState::Unknown)
    };
    install_replacing_dead_record(plan, state).map(|(created, _)| created)
}

#[cfg(test)]
pub(super) fn install_exact_plan_files(plan: &Plan) -> io::Result<Vec<PathBuf>> {
    let bytes = serde_json::to_vec(plan).map_err(io::Error::other)?;
    let files = [("plan.json", bytes.as_slice())];
    crate::pr_watch_service_install::install_exact_files(
        &plan.home,
        &plan.directory,
        &plan.unit_path,
        plan.uid,
        &files,
        plan.unit.as_bytes(),
    )
}

pub(super) fn matches_fresh_generation(fresh: &Plan, installed_bytes: &[u8]) -> io::Result<bool> {
    Ok(serde_json::to_vec(fresh).map_err(io::Error::other)? == installed_bytes)
}

pub(super) fn now_unix_ms() -> io::Result<u64> {
    let value = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_millis();
    Ok(u64::try_from(value).unwrap_or(u64::MAX))
}
