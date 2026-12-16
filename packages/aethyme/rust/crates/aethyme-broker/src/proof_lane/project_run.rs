//! `proof project <lane> start|resume`: the gates in front of a session.
//! A project is refused while another session holds it or its lane, while
//! `DECISIONS.md` has open entries (the human's answer is awaited, not
//! guessed), when `start`/`resume` do not match its state, and when the lane
//! budget has no room. Refusals cost no tokens and write no ledger row.

use std::path::{Path, PathBuf};

use super::config::ProofConfig;
use super::ledger::{self, LedgerRow};
use super::project_admission::{admit, usage};
use super::project_dir::workdir;
use super::project_lock::{LANE_LOCK, try_lock};
use super::project_report::{ProjectAction, ProjectReport};
use super::project_session::{SessionPlan, session};
use super::project_state::{ProjectState, derive};

/// What to run and where.
#[derive(Debug, Clone)]
pub struct ProjectRequest {
    pub main_root: PathBuf,
    /// Any checkout of the repository; Git reads run here.
    pub checkout: PathBuf,
    pub lane: super::lane::ProjectLane,
    pub name: String,
    pub action: ProjectAction,
    /// The revision to refresh to; the integration head when unset.
    pub head: Option<String>,
}

fn last_row<'a>(rows: &'a [LedgerRow], request: &ProjectRequest) -> Option<&'a LedgerRow> {
    rows.iter().rev().find(|row| {
        row.lane == request.lane.as_str() && row.project.as_deref() == Some(&request.name)
    })
}

/// The refusal for `state` under `action`, if any.
fn refusal(action: ProjectAction, state: ProjectState) -> Option<&'static str> {
    match (action, state) {
        (_, ProjectState::AwaitingDecision) => Some("awaiting_decision"),
        (ProjectAction::Resume, ProjectState::New) => Some("not_started"),
        (ProjectAction::Start, ProjectState::New | ProjectState::Unavailable) => None,
        (ProjectAction::Start, _) => Some("already_started"),
        _ => None,
    }
}

pub fn run(config: &ProofConfig, request: &ProjectRequest) -> ProjectReport {
    let lane_config = request.lane.config(config);
    let mut report = ProjectReport::bare(request.lane, &request.name, request.action);
    if !lane_config.enabled {
        report.status = "disabled";
        return report;
    }
    let Some(spec) = lane_config.find(&request.name) else {
        report.status = "unknown_project";
        report.error = Some(format!(
            "[proof.{}] has no project named {:?}",
            request.lane.as_str(),
            request.name
        ));
        return report;
    };
    let main_root = request.main_root.as_path();
    if request.lane == super::lane::ProjectLane::Flight
        && !lane_config.allow_semantics_extension
        && let Some(reason) = super::semantics_pin::load(main_root).and_then(|pin| pin.tainted)
    {
        report.status = "semantics_tainted";
        report.error = Some(format!(
            "{reason}; run `aethyme broker advanced proof project flight repin-semantics`"
        ));
        report.semantics_tainted = Some(reason);
        return report;
    }
    let locks = try_lock(main_root, request.lane, &request.name)
        .and_then(|project| Ok((project, try_lock(main_root, request.lane, LANE_LOCK)?)));
    let (_project_lock, _lane_lock) = match locks {
        Ok((Some(project), Some(lane))) => (project, lane),
        Ok((None, _)) => {
            report.status = "already_running";
            report.state_before = Some(ProjectState::Running);
            return report;
        }
        Ok((Some(_), None)) => {
            report.status = "lane_busy";
            return report;
        }
        Err(error) => {
            report.status = "refresh_failed";
            report.error = Some(format!("cannot take the project lock: {error}"));
            return report;
        }
    };
    let (rows, _) = ledger::load_all(main_root);
    let dir = workdir(main_root, request.lane, &request.name);
    let reading = derive(&dir, request.lane, false, last_row(&rows, request));
    report.state_before = Some(reading.state);
    report.open_decisions = reading.open_decisions;
    if let Some(status) = refusal(request.action, reading.state) {
        report.status = status;
        return report;
    }
    let spent = usage(&rows, request.lane.as_str(), crate::clock::epoch_ms());
    report.usage = Some(spent);
    if let Err(key) = admit(&spent, &lane_config.budget) {
        report.status = "budget_refused";
        report.budget_refused = Some(key);
        return report;
    }
    finish_run(config, request, spec, report)
}

fn finish_run(
    config: &ProofConfig,
    request: &ProjectRequest,
    spec: &super::config_lane::ProjectSpec,
    mut report: ProjectReport,
) -> ProjectReport {
    let lane_config = request.lane.config(config);
    let head =
        match super::project_refresh::resolve_head(&request.checkout, request.head.as_deref()) {
            Ok(head) => head,
            Err(error) => {
                report.status = "head_unresolved";
                report.error = Some(error);
                return report;
            }
        };
    report.head = Some(head.clone());
    report.workdir = Some(
        workdir(&request.main_root, request.lane, &request.name)
            .display()
            .to_string(),
    );
    let plan = SessionPlan {
        main_root: &request.main_root,
        checkout: &request.checkout,
        lane: request.lane,
        config: lane_config,
        spec,
        head,
        action: request.action,
    };
    let scratch: &Path = &request.main_root.join(".aethyme/run/proof-scratch");
    session(&plan, scratch, &mut report);
    let reading = derive(
        &workdir(&request.main_root, request.lane, &request.name),
        request.lane,
        false,
        report.row.as_ref(),
    );
    report.state_after = Some(reading.state);
    report.open_decisions = reading.open_decisions;
    report
}
