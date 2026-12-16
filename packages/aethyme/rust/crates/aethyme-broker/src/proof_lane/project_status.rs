//! `proof project <lane> status|list` and the project block of `proof
//! status`: read-only views derived from the files and the ledger.

use std::path::Path;

use serde::Serialize;

use super::config::ProofConfig;
use super::config_lane::ProjectBudget;
use super::decisions::OpenDecision;
use super::lane::ProjectLane;
use super::ledger::{self, LedgerRow};
use super::project_admission::{ProjectUsage, usage};
use super::project_dir::{load_sidecar, workdir};
use super::project_lock::is_held;
use super::project_state::{ProjectState, derive};

pub const PROJECT_LIST_SCHEMA: &str = "aethyme.proof-project-list/v1";

#[derive(Debug, Clone, Serialize)]
pub struct ProjectSummary {
    pub lane: ProjectLane,
    pub name: String,
    pub state: ProjectState,
    pub workdir: String,
    pub open_decisions: Vec<OpenDecision>,
    pub report_outcome: Option<String>,
    /// The revision the workdir's source was last refreshed to.
    pub head: Option<String>,
    pub last_session: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProjectListReport {
    pub schema: &'static str,
    pub lane: ProjectLane,
    pub enabled: bool,
    pub usage: ProjectUsage,
    pub budget: ProjectBudget,
    /// Flight: why the shared semantics is tainted, blocking every project.
    pub semantics_tainted: Option<String>,
    pub projects: Vec<ProjectSummary>,
}

fn summarize(
    main_root: &Path,
    lane: ProjectLane,
    name: &str,
    rows: &[LedgerRow],
) -> ProjectSummary {
    let dir = workdir(main_root, lane, name);
    let last = rows
        .iter()
        .rev()
        .find(|row| row.lane == lane.as_str() && row.project.as_deref() == Some(name));
    let reading = derive(&dir, lane, is_held(main_root, lane, name), last);
    ProjectSummary {
        lane,
        name: name.to_string(),
        state: reading.state,
        workdir: dir.display().to_string(),
        open_decisions: reading.open_decisions,
        report_outcome: reading.report_outcome,
        head: load_sidecar(main_root, lane, name).head,
        last_session: last.map(|row| row.ts.clone()),
    }
}

/// The lane's list view. A disabled lane reads nothing.
pub fn list(config: &ProofConfig, main_root: &Path, lane: ProjectLane) -> ProjectListReport {
    let lane_config = lane.config(config);
    let mut report = ProjectListReport {
        schema: PROJECT_LIST_SCHEMA,
        lane,
        enabled: lane_config.enabled,
        usage: ProjectUsage::default(),
        budget: lane_config.budget,
        semantics_tainted: None,
        projects: Vec::new(),
    };
    if !lane_config.enabled {
        return report;
    }
    if lane == ProjectLane::Flight {
        report.semantics_tainted =
            super::semantics_pin::load(main_root).and_then(|pin| pin.tainted);
    }
    let (rows, _) = ledger::load_all(main_root);
    report.usage = usage(&rows, lane.as_str(), crate::clock::epoch_ms());
    report.projects = lane_config
        .project
        .iter()
        .map(|spec| summarize(main_root, lane, &spec.name, &rows))
        .collect();
    report
}

/// Every project of every enabled lane, for `proof status`; empty (and no
/// file read) when no lane is enabled.
pub fn summaries(config: &ProofConfig, main_root: &Path) -> Vec<ProjectSummary> {
    [ProjectLane::Flight, ProjectLane::Cert]
        .into_iter()
        .flat_map(|lane| list(config, main_root, lane).projects)
        .collect()
}
