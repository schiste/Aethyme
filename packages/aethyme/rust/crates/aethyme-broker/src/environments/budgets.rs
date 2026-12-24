//! Declared budgets and their trends (#1239).
//!
//! `[budgets.seconds]` and `[budgets.memory_mib]` in `environments.toml`
//! declare what a repository promises: how long a warm `up` takes, how much
//! memory a profile needs. Aethyme times every lifecycle step it drives
//! (`up.<profile>` for a warm up, `up.cold` for one that provisioned, `park`,
//! `down`, and `provision|start|health.<component>`), records any duration a
//! hook reports in its receipt's `metrics` object, and keeps a bounded window
//! per metric in `environments.db` (failures apart, so a crash loop never
//! reads as fast). Memory comes from the supervisor's footprint samples
//! (#1218), as `memory.<profile>`.
//!
//! `env budgets` reports, per metric, the count, p50, p95, latest value, the
//! trend between the older and newer halves of the window, and a status:
//! `ok` (p95 within budget), `watch` (only p50 within), `over` (p50 over),
//! `no-data`, or `no-budget` for a measured metric nothing constrains.

use serde::Serialize;

mod hook_receipts;
mod proposals;
mod reporting;
mod statistics;

pub use hook_receipts::hook_metrics;
pub use proposals::propose;
pub use reporting::{over_budget, report, repository_over_budget};
use statistics::metric;
pub use statistics::percentile;

/// Fewest values a trend is computed from: two per half.
pub const MIN_TREND_VALUES: usize = 4;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MetricReport {
    pub metric: String,
    /// `seconds` or `memory_mib`.
    pub unit: &'static str,
    pub budget: Option<u64>,
    pub count: usize,
    pub failures: usize,
    pub p50: Option<f64>,
    pub p95: Option<f64>,
    pub latest: Option<f64>,
    pub trend: Option<Trend>,
    pub status: &'static str,
}

/// The newer half of the window against the older half.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Trend {
    pub older_p50: f64,
    pub newer_p50: f64,
    /// Positive when the newer half is slower or larger.
    pub change_pct: f64,
}

/// Fewest successful runs a budget change is proposed from.
pub const MIN_PROPOSAL_VALUES: usize = 10;

/// Headroom a proposed budget leaves above the measured p95.
pub const PROPOSAL_HEADROOM: f64 = 1.5;

/// A change `env calibrate` proposes to one declared budget (#1239).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BudgetProposal {
    pub metric: String,
    /// `seconds` or `memory_mib`.
    pub unit: &'static str,
    /// The key under `[budgets.seconds]` or `[budgets.memory_mib]`.
    pub key: String,
    pub current: u64,
    pub proposed: u64,
    pub count: usize,
    pub p50: f64,
    pub p95: f64,
    /// `raise` (p50 over: the budget was never realistic) or `tighten` (the
    /// measured p95 with headroom is under half of it).
    pub reason: &'static str,
}
