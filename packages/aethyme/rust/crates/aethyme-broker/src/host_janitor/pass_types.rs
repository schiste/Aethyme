//! What a pass takes and how it can fail.

use super::*;

/// How far a pass goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Propose only (`janitor plan`).
    Plan,
    /// Propose and list tool steps, remove nothing (`run --dry-run`).
    DryRun,
    /// Remove, run tools, notify, write the receipt.
    Apply,
}

/// Everything a pass reads from the outside world, replaceable in tests.
pub struct Seams<'a> {
    pub now_ms: u64,
    pub free: &'a mut dyn FnMut(&Path) -> Option<u64>,
    pub cwds: &'a mut dyn FnMut() -> Cwds,
    pub tool: &'a mut toolgc::Runner<'a>,
    pub notify: &'a mut dyn FnMut(&str) -> bool,
    /// Runs `aethyme` in one repository ([`repositories::serve`]).
    pub repository: &'a mut repositories::Runner<'a>,
    /// Whether host memory is critical: no repository child starts then.
    pub memory_critical: &'a mut dyn FnMut() -> bool,
    pub live_scratch: Vec<PathBuf>,
    /// What could need an old toolchain, read by the given time.
    pub toolchain_evidence: &'a mut dyn FnMut(Instant) -> toolchains::Evidence,
    /// Where package-manager tools are looked up ([`toolgc::search_path`]).
    pub tool_path: Vec<PathBuf>,
}

/// One pass's inputs.
pub struct PassInputs<'a> {
    pub host_state: &'a Path,
    pub policy: &'a Policy,
    pub roots: &'a Roots,
    pub mode: Mode,
    pub scheduled: bool,
}

/// Why a pass did not run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PassError {
    /// Another pass holds the janitor lock.
    Busy(String),
    Failed(String),
}

impl std::fmt::Display for PassError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Busy(message) | Self::Failed(message) => formatter.write_str(message),
        }
    }
}
