//! One bounded session of a project: refresh the workdir, run the lane
//! adapter in it under the lane's budget, then record what happened.

use std::path::Path;
use std::time::Duration;

use super::adapter::{AdapterRun, run_adapter_json};
use super::config_lane::{ProjectLaneConfig, ProjectSpec};
use super::lane::ProjectLane;
use super::project_dir::workdir;
use super::project_report::{ProjectAction, ProjectReport};
use super::project_target::ProjectTarget;

/// Everything a session needs once the gates have passed.
pub(super) struct SessionPlan<'a> {
    pub main_root: &'a Path,
    pub checkout: &'a Path,
    pub lane: ProjectLane,
    pub config: &'a ProjectLaneConfig,
    pub spec: &'a ProjectSpec,
    pub head: String,
    pub action: ProjectAction,
}

/// Run the adapter in `dir` and return its out directory with the result.
fn run_in(plan: &SessionPlan<'_>, dir: &Path) -> (std::path::PathBuf, AdapterRun) {
    let target = ProjectTarget::new(
        (plan.lane, plan.config, plan.spec),
        dir,
        &plan.head,
        plan.action,
    );
    let out_dir = plan.main_root.join(super::sweep::RUNS_DIR).join(format!(
        "{}-{}-{}",
        crate::clock::epoch_ms(),
        plan.lane.as_str(),
        plan.spec.name
    ));
    let adapter = plan.main_root.join(plan.config.adapter_for(plan.lane));
    let run = {
        let _span = crate::phase_telemetry::span("proof_project_session");
        run_adapter_json(
            &adapter,
            &target,
            target.budget,
            &out_dir,
            dir,
            Duration::from_secs(plan.config.budget.max_wall_seconds_per_session),
        )
    };
    crate::phase_telemetry::add_keyed(
        "proof_project_outcome",
        run.outcome.as_str(),
        Duration::from_millis(run.wall_ms),
    );
    (out_dir, run)
}

/// Refresh, digest, run, digest again, append the row. Fills `report`.
pub(super) fn session(plan: &SessionPlan<'_>, scratch: &Path, report: &mut ProjectReport) {
    let name = plan.spec.name.as_str();
    let dir = workdir(plan.main_root, plan.lane, name);
    match super::project_refresh::refresh(
        plan.main_root,
        plan.checkout,
        &plan.head,
        (plan.lane, name),
        scratch,
    ) {
        Ok(refresh) => report.refresh = Some(refresh),
        Err(error) => {
            report.status = "refresh_failed";
            report.error = Some(error);
            return;
        }
    }
    let before = match super::owner_files::collect(&dir, plan.lane) {
        Ok(files) => files,
        Err(error) => {
            report.status = "refresh_failed";
            report.error = Some(format!("cannot read the owner-only files: {error}"));
            return;
        }
    };
    // Right before the adapter: the broker's own trusted build of the
    // semantics, and its digest checked against the pin.
    let semantics = match super::semantics_check::snapshot(plan.main_root, plan.lane, plan.config) {
        Ok(snapshot) => snapshot,
        Err((status, reason)) => {
            report.status = status;
            report.semantics_tainted = (status == "semantics_tainted").then(|| reason.clone());
            report.error = Some(reason);
            return;
        }
    };
    let (out_dir, run) = run_in(plan, &dir);
    report.adapter_claims = run.claims.clone();
    super::project_finish::finish(plan, &dir, (&out_dir, run), (before, semantics), report);
}
