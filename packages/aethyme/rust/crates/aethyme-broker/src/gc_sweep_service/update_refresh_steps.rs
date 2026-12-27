//! The refresh an update performs within its budget.

use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) fn refresh_for_update_within(
    home: &Path,
    uid: u32,
    managed_root: &Path,
    active: &std::ffi::OsStr,
    deadline: std::time::Instant,
    runtime: impl FnOnce() -> io::Result<RuntimePair>,
    mut label_state: impl FnMut(u32, &str) -> io::Result<crate::scheduled_service::launchd::LabelState>,
    mut run: impl FnMut(&[String]) -> io::Result<crate::scheduled_service::launchd::Observation>,
) -> UpdateRefresh {
    let mut report = UpdateRefresh::default();
    let Ok(entries) = fs::read_dir(home.join(SERVICE_DIRECTORY)) else {
        return report;
    };
    let mut uuids: Vec<String> = entries
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| crate::store::repository_identity::validate_uuid_v4(name).is_ok())
        .collect();
    uuids.sort();
    let versions = managed_root.join("versions");
    let mut runtime = Some(runtime);
    let mut resolved: Option<Result<RuntimePair, String>> = None;
    for uuid in uuids {
        let Ok(record) = read_record(home, &uuid, uid) else {
            continue;
        };
        // The recorded router only selects candidates and names the bundle
        // to keep; the refresh itself acts on the verified plan.
        let Some(router) = record.router.as_deref() else {
            continue;
        };
        let Some(version_directory) = router.parent() else {
            continue;
        };
        if version_directory.parent() != Some(versions.as_path()) {
            continue;
        }
        let Some(bundle) = version_directory.file_name() else {
            continue;
        };
        if !needs_update_refresh(bundle, active, router.exists()) {
            continue;
        }
        if std::time::Instant::now() >= deadline {
            // Out of budget: launchd was not asked, so this is unknown. The
            // bundle stays; the next update or `gc service status` retries.
            let mut outcome = RefreshOutcome::new(&uuid);
            outcome.outcome = "label_state_unknown";
            outcome.error = Some("the update's GC service refresh budget was spent".into());
            outcome.kept_bundle = bundle.to_str().map(str::to_string);
            crate::warn_unrecorded(
                "record the GC service refresh",
                write_refresh_receipt(home, &uuid, &outcome),
            );
            crate::phase_telemetry::add("gc_service_refresh_budget_spent", Duration::ZERO);
            report.protected_bundles.push(bundle.to_os_string());
            report.outcomes.push(outcome);
            continue;
        }
        let pair = resolved.get_or_insert_with(|| match runtime.take() {
            Some(resolve) => resolve().map_err(|error| error.to_string()),
            None => Err("the new runtime pair was not resolved".to_string()),
        });
        let outcome = refresh_record_with(
            home,
            &uuid,
            uid,
            pair.as_ref().map_err(String::as_str),
            &mut label_state,
            &mut run,
        );
        let mut outcome = outcome;
        if outcome.keep_previous_runtime {
            outcome.kept_bundle = bundle.to_str().map(str::to_string);
            report.protected_bundles.push(bundle.to_os_string());
        }
        report.outcomes.push(outcome);
    }
    report
}

/// `gc service refresh`: rebind this repository's service to the running
/// installer-managed runtime.
#[cfg(target_os = "macos")]
pub(crate) fn refresh_current(home: &Path, uuid: &str) -> RefreshOutcome {
    // SAFETY: geteuid has no preconditions and reads this process's effective user ID.
    let uid = unsafe { libc::geteuid() };
    let runtime = std::env::current_exe()
        .and_then(|current| runtime_pair(&current))
        .map_err(|error| error.to_string());
    refresh_record_with(
        home,
        uuid,
        uid,
        runtime.as_ref().map_err(String::as_str),
        crate::scheduled_service::launchd::label_state,
        launchctl,
    )
}

/// Whether an update that just selected bundle `active` must rebind a
/// service whose recorded router lies in `bundle`: every other bundle,
/// including the one kept as `previous`, and any bundle whose router is gone.
pub(super) fn needs_update_refresh(
    bundle: &std::ffi::OsStr,
    active: &std::ffi::OsStr,
    router_present: bool,
) -> bool {
    bundle != active || !router_present
}
