//! A project's state, derived from its files each time and never cached.
//!
//! Order of precedence: a held lock is `running`; an open `DECISIONS.md`
//! entry is `awaiting_decision` (the skill's STOP: the session loop ends and
//! waits for the human); a report heading in `REPORT.md` is `reported`; a
//! last session that ended `adapter_unavailable` is `unavailable`; any state
//! file or earlier session is `idle` (work remains); otherwise `new`.
//!
//! The report marker is the skill's step 8: the report opens with
//! `# <project> — <lane> lane: <outcome>`.

use std::path::Path;

use serde::Serialize;

use super::decisions::{OpenDecision, read_open};
use super::lane::ProjectLane;
use super::ledger::{LedgerRow, ProofOutcome};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectState {
    New,
    Running,
    AwaitingDecision,
    Idle,
    Reported,
    Unavailable,
}

impl ProjectState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::New => "new",
            Self::Running => "running",
            Self::AwaitingDecision => "awaiting_decision",
            Self::Idle => "idle",
            Self::Reported => "reported",
            Self::Unavailable => "unavailable",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct StateReading {
    pub state: ProjectState,
    pub open_decisions: Vec<OpenDecision>,
    /// The outcome label of the report heading, when there is one.
    pub report_outcome: Option<String>,
}

/// The outcome in `<state>/REPORT.md`'s first heading, `None` without one.
pub fn report_outcome(workdir: &Path, lane: ProjectLane) -> Option<String> {
    let text = std::fs::read_to_string(workdir.join(lane.state_dir()).join("REPORT.md")).ok()?;
    let heading = text.lines().find(|line| !line.trim().is_empty())?;
    let marker = format!(" — {} lane:", lane.as_str());
    let (title, outcome) = heading.strip_prefix("# ")?.split_once(&marker)?;
    let outcome = outcome.trim();
    (!title.trim().is_empty() && !outcome.is_empty()).then(|| outcome.to_string())
}

/// Derive the state of the project at `workdir`. `running` is whether its
/// lock is held; `last` is its most recent ledger row.
pub fn derive(
    workdir: &Path,
    lane: ProjectLane,
    running: bool,
    last: Option<&LedgerRow>,
) -> StateReading {
    let _span = crate::phase_telemetry::span("proof_project_state");
    let open_decisions = read_open(workdir, lane);
    let report_outcome = report_outcome(workdir, lane);
    let has_files = ["NOTES.md", "LOG.md", "DECISIONS.md", "obligations.toml"]
        .iter()
        .any(|name| workdir.join(lane.state_dir()).join(name).is_file());
    let state = if running {
        ProjectState::Running
    } else if !open_decisions.is_empty() {
        ProjectState::AwaitingDecision
    } else if report_outcome.is_some() {
        ProjectState::Reported
    } else if last.is_some_and(|row| row.outcome == ProofOutcome::AdapterUnavailable) {
        ProjectState::Unavailable
    } else if has_files || last.is_some() {
        ProjectState::Idle
    } else {
        ProjectState::New
    };
    StateReading {
        state,
        open_decisions,
        report_outcome,
    }
}
