//! The report of `proof project <lane> start|resume`.

use serde::Serialize;

use super::adapter::AdapterClaims;
use super::decisions::OpenDecision;
use super::lane::ProjectLane;
use super::ledger::LedgerRow;
use super::project_admission::ProjectUsage;
use super::project_refresh::RefreshReport;
use super::project_state::ProjectState;

pub const PROJECT_SCHEMA: &str = "aethyme.proof-project/v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectAction {
    Start,
    Resume,
}

impl ProjectAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Resume => "resume",
        }
    }
}

/// `status` is `completed` (a session ran; see `row`), or why none did:
/// `disabled`, `unknown_project`, `already_running`, `lane_busy`,
/// `awaiting_decision`, `already_started`, `not_started`, `budget_refused`,
/// `head_unresolved` or `refresh_failed`.
#[derive(Debug, Clone, Serialize)]
pub struct ProjectReport {
    pub schema: &'static str,
    pub lane: ProjectLane,
    pub project: String,
    pub action: &'static str,
    pub status: &'static str,
    pub state_before: Option<ProjectState>,
    pub state_after: Option<ProjectState>,
    pub open_decisions: Vec<OpenDecision>,
    pub head: Option<String>,
    pub workdir: Option<String>,
    pub refresh: Option<RefreshReport>,
    pub row: Option<LedgerRow>,
    /// The `[proof.<lane>.budget]` key that refused the session.
    pub budget_refused: Option<&'static str>,
    pub usage: Option<ProjectUsage>,
    /// The owner-only files differ from the previous session's record.
    pub pinned_changed: bool,
    pub pinned_changed_paths: Vec<String>,
    /// Owner-only files that changed while the session ran: the adapter's
    /// sandbox should make this impossible, so any entry is a breach.
    pub pinned_modified_during_session: Vec<String>,
    pub adapter_claims: Option<AdapterClaims>,
    /// Why the shared semantics is tainted (flight sessions are blocked until
    /// `repin-semantics`); set by a session that found it so.
    pub semantics_tainted: Option<String>,
    pub error: Option<String>,
}

impl ProjectReport {
    pub fn bare(lane: ProjectLane, project: &str, action: ProjectAction) -> Self {
        Self {
            schema: PROJECT_SCHEMA,
            lane,
            project: project.to_string(),
            action: action.as_str(),
            status: "completed",
            state_before: None,
            state_after: None,
            open_decisions: Vec::new(),
            head: None,
            workdir: None,
            refresh: None,
            row: None,
            budget_refused: None,
            usage: None,
            pinned_changed: false,
            pinned_changed_paths: Vec::new(),
            pinned_modified_during_session: Vec::new(),
            adapter_claims: None,
            semantics_tainted: None,
            error: None,
        }
    }
}
