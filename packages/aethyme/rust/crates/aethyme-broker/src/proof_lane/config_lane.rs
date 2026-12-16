//! `[proof.flight]` and `[proof.cert]`: the approval-gated project lanes.
//! Unlike breeze they are not per diff: each named project is a long-lived
//! piece of work whose state lives in a persistent workdir, and a session is
//! one bounded adapter run over it. A lane that is not `enabled` costs
//! nothing beyond the config read that already happened.

use serde::{Deserialize, Serialize};

use super::config_limits::ProofKillCriteria;
use super::lane::ProjectLane;

/// The reference flight adapter shipped with Aethyme.
pub const FLIGHT_ADAPTER: &str = "packages/aethyme/scripts/adapters/code-proof-flight.sh";
/// The reference cert adapter shipped with Aethyme.
pub const CERT_ADAPTER: &str = "packages/aethyme/scripts/adapters/code-proof-cert.sh";

/// `[proof.<lane>.budget]`: hard limits per session, per day and per week.
/// Counted per lane over the ledger; refused work is reported, never queued.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ProjectBudget {
    /// Sessions started per UTC day, across every project of the lane.
    pub max_sessions_per_day: u32,
    /// Per session; also what each admitted session reserves.
    pub max_tokens_per_session: u64,
    pub max_wall_seconds_per_session: u64,
    /// Over the trailing seven days, across every project of the lane.
    pub max_tokens_per_week: u64,
}

impl Default for ProjectBudget {
    fn default() -> Self {
        Self {
            max_sessions_per_day: 2,
            max_tokens_per_session: 2_000_000,
            max_wall_seconds_per_session: 7_200,
            max_tokens_per_week: 20_000_000,
        }
    }
}

/// One `[[proof.<lane>.project]]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectSpec {
    /// `[a-z0-9-]{1,40}`; names the workdir.
    pub name: String,
    /// The scope given to the agent (globs, repository relative).
    pub paths: Vec<String>,
}

/// `[proof.flight]` or `[proof.cert]`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ProjectLaneConfig {
    pub enabled: bool,
    /// Repository-relative adapter; the lane's reference adapter when unset.
    pub adapter: Option<String>,
    /// Flight only: let the agent write the skill's shared `semantics/`.
    /// Denied by the sandbox unless this is true.
    pub allow_semantics_extension: bool,
    /// Flight only: the code-proof skill directory (absolute). The broker
    /// digests `<skill_dir>/semantics/.lake` around every session and hands
    /// the directory to the adapter. Unset: the broker's
    /// `CODE_PROOF_SKILL_DIR`.
    pub skill_dir: Option<String>,
    /// Flight only: the command that builds the semantics, run by the broker
    /// in `<skill_dir>/semantics` before each session. Default `lake build`
    /// (through the skill's `scripts/memguard.sh` when it ships one).
    pub semantics_build: Option<Vec<String>>,
    /// Flight only: how dependencies are fetched on the clean path (after
    /// `.lake` is deleted), as an argv in `<skill_dir>/semantics`. Unset: the
    /// build itself fetches them at the lake manifest's pinned revisions (the
    /// skill documents no cache command).
    pub semantics_fetch: Option<Vec<String>>,
    pub project: Vec<ProjectSpec>,
    pub budget: ProjectBudget,
    pub kill: ProofKillCriteria,
}

impl ProjectLaneConfig {
    /// The adapter path for `lane`: the configured one or the reference.
    pub fn adapter_for(&self, lane: ProjectLane) -> String {
        self.adapter.clone().unwrap_or_else(|| match lane {
            ProjectLane::Flight => FLIGHT_ADAPTER.into(),
            ProjectLane::Cert => CERT_ADAPTER.into(),
        })
    }

    pub fn find(&self, name: &str) -> Option<&ProjectSpec> {
        self.project.iter().find(|spec| spec.name == name)
    }
}
