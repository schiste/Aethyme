//! What a reclaim pass would do, and did.

use super::*;

/// Per-agent activity read twice, a gap apart.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Activity {
    pub cpu_seconds: Option<f64>,
    /// Milliseconds since the controlling terminal was last read or written;
    /// `None` without a terminal or when it cannot be read.
    pub tty_idle_ms: Option<i64>,
}

pub(crate) trait Host {
    fn activity(&mut self, pids: &[i64]) -> BTreeMap<i64, Activity>;
    fn table(&mut self) -> Option<Vec<ProcRow>>;
    fn signal(&mut self, pid: i64, kill: bool) -> Result<(), std::io::Error>;
    fn pause(&mut self, duration: Duration);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Outcome {
    WouldTerminate,
    Terminated,
    Killed,
    ExitedAfterTerm,
    Gone,
    IdentityChanged,
    SignalFailed,
}

#[derive(Debug, serde::Serialize)]
pub(super) struct ProcessOutcome {
    pub(super) pid: i64,
    pub(super) outcome: Outcome,
}

#[derive(Debug, serde::Serialize)]
pub(super) struct UnitPlan {
    pub(super) root_pid: i64,
    pub(super) kind: &'static str,
    pub(super) process_count: usize,
    pub(super) rss_bytes: u64,
    pub(super) processes: Vec<ProcessOutcome>,
}

#[derive(Debug, serde::Serialize)]
pub(super) struct AgentPlan {
    pub(super) agent_pid: i64,
    pub(super) agent_kind: &'static str,
    pub(super) eligible: bool,
    pub(super) idle_ms: Option<i64>,
    /// Why the agent was kept; empty when eligible.
    pub(super) reasons: Vec<&'static str>,
    pub(super) units: Vec<UnitPlan>,
}

#[derive(Debug, Default, serde::Serialize)]
pub(super) struct ReclaimTotals {
    pub(super) agents_considered: usize,
    pub(super) agents_eligible: usize,
    pub(super) units: usize,
    pub(super) processes: usize,
    pub(super) rss_bytes: u64,
    pub(super) terminated: usize,
    pub(super) killed: usize,
    pub(super) exited_after_term: usize,
    pub(super) skipped_or_failed: usize,
}

#[derive(Debug, serde::Serialize)]
pub(crate) struct Reclaim {
    pub(super) mode: &'static str,
    pub(super) idle_hours: u64,
    pub(super) grace_seconds: u64,
    pub(super) idle_signal: &'static str,
    pub(super) restart_note: &'static str,
    pub(super) agents: Vec<AgentPlan>,
    pub(super) totals: ReclaimTotals,
}

pub(super) const IDLE_SIGNAL: &str = "an agent is idle when its controlling terminal has seen no input or output for at least --idle-hours (smallest of that and any broker session idle time for the same agent), its CPU time did not advance across two samples a few seconds apart, and no broker session of it is active; an agent without a readable terminal and without a broker session has no idle evidence and is kept";

pub(super) const RESTART_NOTE: &str = "not verified: neither Codex nor Claude Code is known to restart a stdio MCP server that exits mid-session, so an agent whose servers were reclaimed may need a restart (Codex has no MCP reload; Claude Code can reconnect through /mcp). Hence the default is report-only.";
