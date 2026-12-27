//! Per-environment resource accounting and `env calibrate` (#1218).
//!
//! Pool limits and profile units start as guesses. The supervisor samples
//! every active environment's memory and CPU on a low-frequency tick and
//! keeps a bounded history per profile; `env calibrate` turns that history
//! into a proposed `units` per profile and `limit` per pool, printed as a diff
//! of `environments.toml` and never written.
//!
//! Measurement, per runtime (`method`):
//!
//! - `process`: the summed resident size and CPU of the component's process
//!   group, from one bounded `ps` snapshot (`ps_rss`). Like the pressure
//!   report this is observational: pages shared between processes are
//!   counted once per process.
//! - `compose` / `container`: `<engine> stats --no-stream` on the recorded
//!   full ids (`engine_stats`).
//! - `hooks` / `static`: nothing runs, so nothing is measured.
//!
//! Unknown stays `null`, never `0`. Container engines that run in a VM
//! (Docker Desktop, Colima, OrbStack, Podman machine on macOS) reserve VM
//! memory that container stats never show and that parking does not return;
//! calibrate reports it separately and subtracts it from the budget.

use serde::Serialize;
use std::collections::BTreeMap;
use std::time::Duration;

mod calibration;
mod containers;
mod host;
mod process_table;
mod sampling;

pub use calibration::{calibrate, proposal_diff};
pub use containers::container_stats;
use containers::engine_memory;
pub use host::{engine_vm_bytes, host_memory_bytes};
pub use process_table::{parse_mem_usage, parse_process_table, process_table};
pub use sampling::sample;

/// Samples kept per (repository, profile).
pub const HISTORY_PER_PROFILE: usize = 200;

/// Fewer samples than this per profile is "insufficient history".
pub const MIN_SAMPLES: usize = 10;

pub const DEFAULT_RAM_FRACTION: f64 = 0.5;

pub const SAMPLE_INTERVAL: Duration = Duration::from_secs(60);

const PS_LIMIT: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Sample {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu_pct: Option<f64>,
    pub method: String,
    pub sampled_at: i64,
}

/// One row of a bounded process-table snapshot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProcessRow {
    pub pid: i32,
    pub pgid: i32,
    pub rss_bytes: u64,
    pub cpu_pct: f64,
}

/// Memory and CPU per container, from one `stats` call per engine for every
/// container sampled this tick, bounded by [`STATS_BUDGET`] so a hung engine
/// cannot stall the supervisor (and its lease renewals).
pub type ContainerStats = BTreeMap<String, (u64, f64)>;

const STATS_BUDGET: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProfileFootprint {
    pub profile: String,
    pub samples: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub p50_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub p95_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub peak_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proposed_units: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Calibration {
    pub host_memory_bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub engine_vm: Option<(String, u64)>,
    pub ram_fraction: f64,
    pub budget_bytes: u64,
    pub unit_bytes: u64,
    pub profiles: Vec<ProfileFootprint>,
    /// Proposed limit per repository pool. Host pools are sized in host
    /// state, never by one repository.
    pub pools: BTreeMap<String, u32>,
    /// Profiles with too little history to calibrate.
    pub insufficient: Vec<String>,
    /// Why no units or limits are proposed, when they are not: a proposal
    /// that rescaled some profiles but kept another's old `units` would mix
    /// two unit sizes in one pool.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub withheld: Option<String>,
}
