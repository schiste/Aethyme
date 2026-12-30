//! Moving one installed service to another runtime.

use super::lifecycle::load;
use super::replace::{plan_files, replace_files};
use super::*;
use crate::scheduled_service::launchd::{LabelState, Observation};
use std::time::Duration;

/// `launchctl bootout` returns before launchd has always let go of the label,
/// and a bootstrap in that window is refused.
const BOOTSTRAP_ATTEMPTS: u32 = 4;
const BOOTSTRAP_PAUSE: Duration = Duration::from_millis(500);

/// The scheduler, as the two questions a rebind asks of it.
pub(super) struct Scheduler<'a> {
    pub(super) state: &'a mut dyn FnMut(u32, &str) -> io::Result<LabelState>,
    pub(super) run: &'a mut dyn FnMut(&[String]) -> io::Result<Observation>,
}

/// Rebind the service recorded as `plan` (whose manifest is `bytes`) to
/// `router` and return the new plan with what happened.
///
/// Everything that can refuse is asked before the running service is touched.
/// An error means the old files are still installed, or were put back.
pub(super) fn rebind(
    plan: &Plan,
    bytes: &[u8],
    router: &Path,
    scheduler: &mut Scheduler<'_>,
) -> io::Result<(Plan, &'static str)> {
    let fresh = Plan::new(
        &plan.repository,
        &plan.repository_uuid,
        &plan.home,
        router,
        &plan.python,
        plan.interval_seconds,
        plan.uid,
    )?;
    let files = plan_files(&fresh)?;
    let _claim = claim_installer(&plan.directory, plan.uid)?;
    if load(&plan.home, &plan.repository_uuid)?.1 != bytes {
        return Err(invalid(
            "service installation changed while claiming refresh",
        ));
    }
    let loaded = match (scheduler.state)(plan.uid, &plan.label)? {
        LabelState::Unknown => {
            return Err(invalid("launchd did not say whether the service is loaded"));
        }
        state => state == LabelState::Loaded,
    };
    if loaded {
        let target = format!("gui/{}/{}", plan.uid, plan.label);
        let stopped = (scheduler.run)(&["bootout".into(), target])? == Observation::Success
            || (scheduler.state)(plan.uid, &plan.label)? == LabelState::NotLoaded;
        if !stopped {
            return Err(invalid("could not unload the service to refresh it"));
        }
    }
    if let Err(error) = replace_files(&files, &plan.directory, plan.uid) {
        if loaded && !bootstrap(plan, scheduler) {
            return Err(io::Error::other(format!(
                "{error}; the previous service was not loaded again"
            )));
        }
        return Err(error);
    }
    let outcome = match loaded {
        false => "refreshed_not_loaded",
        true if bootstrap(&fresh, scheduler) => "refreshed_and_reloaded",
        true => "refreshed_bootstrap_unconfirmed",
    };
    Ok((fresh, outcome))
}

/// Load the unit. Tries again only while launchd says the label is absent.
fn bootstrap(plan: &Plan, scheduler: &mut Scheduler<'_>) -> bool {
    let args = [
        "bootstrap".to_string(),
        format!("gui/{}", plan.uid),
        plan.unit_path.to_string_lossy().into_owned(),
    ];
    for attempt in 1..=BOOTSTRAP_ATTEMPTS {
        if matches!((scheduler.run)(&args), Ok(Observation::Success)) {
            return true;
        }
        match (scheduler.state)(plan.uid, &plan.label) {
            Ok(LabelState::Loaded) => return true,
            Ok(LabelState::NotLoaded) if attempt < BOOTSTRAP_ATTEMPTS => {
                std::thread::sleep(BOOTSTRAP_PAUSE);
            }
            _ => return false,
        }
    }
    false
}
