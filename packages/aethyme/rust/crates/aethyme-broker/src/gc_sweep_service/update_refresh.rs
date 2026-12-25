//! Refreshing the service after an update.

use super::*;

/// What a self-update did to the GC services bound to its installation.
#[derive(Debug, Default)]
pub(crate) struct UpdateRefresh {
    /// Version bundles cleanup must keep this time: a service may still run them.
    pub(crate) protected_bundles: Vec<std::ffi::OsString>,
    pub(crate) outcomes: Vec<RefreshOutcome>,
}

/// Refresh every service whose recorded runtime lies in a bundle of
/// `managed_root` other than the one this update or install just selected
/// as `current` (the bundle of `new_router`), or that is already gone.
///
/// A bundle kept as `previous` counts: it still exists, but a managed tick
/// verifies its runtime against the installation's current selection, so a
/// service bound to it refuses every tick until something rebinds it.
/// Called after the selector switch and before cleanup; it never fails the
/// update.
#[cfg(target_os = "macos")]
pub(crate) fn refresh_for_update(managed_root: &Path, new_router: &Path) -> UpdateRefresh {
    let _span = crate::phase_telemetry::span("gc_service_refresh_for_update");
    let Some(active) = new_router.parent().and_then(Path::file_name) else {
        return UpdateRefresh::default();
    };
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return UpdateRefresh::default();
    };
    let Ok(home) = absolute_directory(&home) else {
        return UpdateRefresh::default();
    };
    // SAFETY: geteuid has no preconditions and reads this process's effective user ID.
    let uid = unsafe { libc::geteuid() };
    if uid == 0 {
        return UpdateRefresh::default();
    }
    refresh_for_update_with(
        &home,
        uid,
        managed_root,
        active,
        || runtime_pair(new_router),
        crate::scheduled_service::launchd::label_state,
        launchctl,
    )
}

/// The whole walk inside one self-update gets this long; services not
/// reached in time keep their bundle and are picked up later.
pub(super) const UPDATE_REFRESH_BUDGET: Duration = Duration::from_secs(30);

pub(super) fn refresh_for_update_with(
    home: &Path,
    uid: u32,
    managed_root: &Path,
    active: &std::ffi::OsStr,
    runtime: impl FnOnce() -> io::Result<RuntimePair>,
    label_state: impl FnMut(u32, &str) -> io::Result<crate::scheduled_service::launchd::LabelState>,
    run: impl FnMut(&[String]) -> io::Result<crate::scheduled_service::launchd::Observation>,
) -> UpdateRefresh {
    refresh_for_update_within(
        home,
        uid,
        managed_root,
        active,
        std::time::Instant::now() + UPDATE_REFRESH_BUDGET,
        runtime,
        label_state,
        run,
    )
}
