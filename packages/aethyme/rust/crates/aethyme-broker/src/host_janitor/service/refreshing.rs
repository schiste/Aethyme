//! Refreshing the service after an update.

use super::*;

pub(super) fn refresh(home: &Path, uid: u32) -> io::Result<Value> {
    let Some((plan, bytes)) = load(home, uid)? else {
        return Ok(json!({"refreshed": false, "reason": "not_installed"}));
    };
    rebind(&plan, &bytes, &current_plan()?)
}

/// After `aethyme update` selected `new_router`: rebind an installed service
/// of this installation. Returns the bundle cleanup must keep (the old one,
/// when the rebind failed) and the outcome. Never fails the update.
/// Only the macOS update path calls it; a unix test build compiles it unused.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn refresh_for_update(
    managed_root: &Path,
    new_router: &Path,
) -> (Vec<std::ffi::OsString>, Option<Value>) {
    let _span = crate::phase_telemetry::span("host_janitor_service_refresh_for_update");
    let Ok(home) = home() else {
        return (Vec::new(), None);
    };
    let uid = uid();
    let installed = match load(&home, uid) {
        Ok(Some(installed)) => installed,
        Ok(None) => return (Vec::new(), None),
        Err(error) => {
            return (
                Vec::new(),
                Some(json!({"service": LABEL, "refreshed": false, "error": error.to_string()})),
            );
        }
    };
    let (plan, bytes) = installed;
    if plan.managed_root != managed_root {
        return (Vec::new(), None);
    }
    let outcome = crate::gc_sweep_service::runtime_pair(new_router)
        .and_then(|runtime| Plan::from_runtime(&home, uid, &runtime))
        .and_then(|fresh| rebind(&plan, &bytes, &fresh));
    match outcome {
        Ok(mut value) => {
            value["service"] = json!(LABEL);
            (Vec::new(), Some(value))
        }
        Err(error) => (
            plan.version_directory
                .file_name()
                .map(|name| vec![name.to_os_string()])
                .unwrap_or_default(),
            Some(json!({
                "service": LABEL,
                "refreshed": false,
                "error": error.to_string(),
                "next_action": REFRESH_COMMAND,
            })),
        ),
    }
}
