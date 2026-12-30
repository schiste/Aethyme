//! Keeping installed services on the runtime an update selected.
//!
//! A service names one exact versioned binary. Without this, the update after
//! next removes that version and every later pass stops with nothing running.

use super::lifecycle::load;
use super::rebind::{Scheduler, rebind};
use super::*;
use serde_json::{Value, json};
use std::ffi::OsString;
use std::time::{Duration, Instant};

/// Services not reached within this keep their runtime until the next update.
#[cfg(target_os = "macos")]
const REFRESH_BUDGET: Duration = Duration::from_secs(30);

/// After an update selected `new_router`: rebind every service that names
/// another version of the same installation. Returns the bundles cleanup must
/// keep and what happened to each service; never fails the update.
#[cfg(target_os = "macos")]
pub(crate) fn refresh_for_update(
    managed_root: &Path,
    new_router: &Path,
) -> (Vec<OsString>, Vec<Value>) {
    let _span = crate::phase_telemetry::span("pr_watch_service_refresh_for_update");
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return (Vec::new(), Vec::new());
    };
    refresh_for_update_with(
        &home,
        managed_root,
        new_router,
        Instant::now() + REFRESH_BUDGET,
        &mut Scheduler {
            state: &mut crate::scheduled_service::launchd::label_state,
            run: &mut crate::scheduled_service::launchd::launchctl,
        },
    )
}

pub(super) fn refresh_for_update_with(
    home: &Path,
    managed_root: &Path,
    new_router: &Path,
    deadline: Instant,
    scheduler: &mut Scheduler<'_>,
) -> (Vec<OsString>, Vec<Value>) {
    let services = home.join("Library/Application Support/Aethyme/watch-services");
    let mut uuids: Vec<String> = fs::read_dir(&services)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|uuid| services.join(uuid).join("plan.json").exists())
        .collect();
    uuids.sort();
    let mut kept = Vec::new();
    let mut outcomes = Vec::new();
    for uuid in uuids {
        if let Some((outcome, bundle)) =
            refresh_one(home, &uuid, managed_root, new_router, deadline, scheduler)
        {
            outcomes.push(outcome);
            kept.extend(bundle);
        }
    }
    (kept, outcomes)
}

/// `None` when the service is current or belongs to another installation.
fn refresh_one(
    home: &Path,
    uuid: &str,
    managed_root: &Path,
    new_router: &Path,
    deadline: Instant,
    scheduler: &mut Scheduler<'_>,
) -> Option<(Value, Option<OsString>)> {
    let mut outcome = json!({
        "service": format!("com.aethyme.pr-watch.{uuid}"),
        "repository_uuid": uuid,
    });
    let (plan, bytes, _) = match load(home, uuid) {
        Ok(installed) => installed,
        Err(error) => {
            outcome["outcome"] = json!("not_verifiable");
            outcome["error"] = json!(error.to_string());
            return Some((outcome, None));
        }
    };
    let versions = managed_root.canonicalize().ok()?.join("versions");
    let bundle = plan.broker.parent()?;
    if bundle.parent() != Some(versions.as_path()) || new_router.canonicalize().ok()? == plan.broker
    {
        return None;
    }
    outcome["previous_plan_digest"] = json!(plan.digest);
    let result = if Instant::now() < deadline {
        rebind(&plan, &bytes, new_router, scheduler)
    } else {
        Err(invalid("the update's service refresh budget was spent"))
    };
    match result {
        Ok((fresh, result)) => {
            outcome["outcome"] = json!(result);
            outcome["plan_digest"] = json!(fresh.digest);
            if result == "refreshed_bootstrap_unconfirmed" {
                outcome["next_action"] = json!(format!(
                    "aethyme broker advanced watch pr service activate --confirm {}",
                    fresh.digest
                ));
            }
            Some((outcome, None))
        }
        Err(error) => {
            outcome["outcome"] = json!("refresh_failed");
            outcome["error"] = json!(error.to_string());
            // The old service still names this version, so cleanup must not
            // remove it. One that is already gone has nothing left to keep.
            let keep = plan.broker.exists().then(|| bundle.file_name()).flatten();
            if let Some(keep) = keep {
                outcome["kept_bundle"] = json!(keep.to_string_lossy());
            }
            Some((outcome, keep.map(OsString::from)))
        }
    }
}

#[cfg(test)]
mod tests;
