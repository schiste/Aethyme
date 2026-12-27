//! What a sustained budget breach does (#1239, through #1238).
//!
//! `[budgets.outcomes]` turns a metric that stays over budget into one
//! tracked issue. Each evaluation is a *window* for every metric that has new
//! runs since the last one (its newest record moved). A window is a breach
//! when the metric is `over`, or when more than `failure_rate_pct` of its
//! runs failed. After `windows` consecutive breaches the metric's issue is
//! upserted (opened, or commented on if already open); once the metric is
//! back to `ok` it is resolved. `watch` holds: neither a breach nor a
//! recovery.
//!
//! The decision is pure ([`evaluate`]); writing the issue goes through an
//! [`OutcomeSink`], so a failed or refused write leaves the issue unmarked
//! and the next window retries it.
//!
//! When the default branch declares an `[[automation.outcomes]]` rule for
//! [`BUDGET_OUTCOME_SOURCE`], every breach and recovery is reported through
//! that rule ([`RuleSink`], #1238's `report_outcome`): the rule's labels,
//! its `issue` switch, the recorded `automation.outcome.reported` event and
//! one issue per metric under `outcome:budget:environments:<metric>`.
//! Without the rule, `[budgets.outcomes] issue = true` keeps writing the
//! issue directly under `env-budget:<repository>:<metric>`.

use super::budgets::MetricReport;
use serde::Serialize;

mod application;
mod evaluation;
mod identity;
mod issue_sink;
mod rendering;
mod routing;
mod rule_report;
mod rule_sink;

pub use application::apply;
pub use evaluation::evaluate;
pub use identity::{fingerprint, outcome_key};
pub use rendering::render;
pub use routing::{act_for_repository, github_slug, route};

/// Fewest runs (successful plus failed) a failure rate is judged from.
pub const MIN_FAILURE_RATE_RUNS: usize = 5;

/// What the last evaluation left for one metric.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OutcomeState {
    /// The newest record seen: a window needs this to move.
    pub head: i64,
    /// Consecutive breached windows.
    pub consecutive: u32,
    /// An issue was opened and not yet resolved.
    pub issue_open: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionKind {
    Upsert,
    Resolve,
}

/// One issue write an evaluation asks for.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OutcomeAction {
    pub kind: ActionKind,
    pub metric: String,
    /// Why: `over`, `failure_rate` or `recovered`.
    pub reason: &'static str,
    pub consecutive: u32,
    pub report: MetricReport,
}

/// The `[[automation.outcomes]]` source a budget rule declares.
pub const BUDGET_OUTCOME_SOURCE: &str = "budget:environments";

/// Writes the issue for one metric. `fingerprint` is stable per repository
/// and metric, so one metric never has two issues.
pub trait OutcomeSink {
    /// The issue fingerprint for `metric`.
    fn fingerprint(&self, repository: &str, metric: &str) -> String {
        fingerprint(repository, metric)
    }
    fn upsert(
        &mut self,
        metric: &str,
        fingerprint: &str,
        title: &str,
        body: &str,
        labels: &[String],
    ) -> Result<String, String>;
    fn resolve(&mut self, metric: &str, fingerprint: &str, body: &str) -> Result<String, String>;
}

/// The result of carrying out one action.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ActionOutcome {
    #[serde(flatten)]
    pub action: OutcomeAction,
    pub fingerprint: String,
    /// `done` or `failed`.
    pub status: &'static str,
    pub detail: String,
}

/// How often the supervisor evaluates budget outcomes.
pub const SUPERVISOR_INTERVAL: std::time::Duration = std::time::Duration::from_secs(15 * 60);

/// One repository's evaluation.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RepositoryOutcomes {
    pub repository: String,
    /// Metrics that had a new window.
    pub windows: usize,
    pub actions: Vec<ActionOutcome>,
}

/// Writes through the #1238 issue upsert, under the repository's trusted
/// `[automation]` policy and journal.
struct RepositorySink<'a> {
    repo: &'a crate::GitRepo,
    slug: String,
}

/// Reports through the repository's [`BUDGET_OUTCOME_SOURCE`] rule. The
/// broker is opened on the first action, so a window with nothing to write
/// never touches broker state. `[budgets.outcomes] labels` are not used:
/// the rule declares its own.
pub struct RuleSink<'a> {
    pub rules: &'a [crate::OutcomeRule],
    pub repository: Option<String>,
    pub issues: &'a mut dyn crate::OutcomeIssueSink,
    pub open_broker: Box<dyn FnMut() -> Result<crate::Broker, String> + 'a>,
    pub broker: Option<crate::Broker>,
    pub now_ms: i64,
}

/// Where a repository's budget issues go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// Through its [`BUDGET_OUTCOME_SOURCE`] outcome rule.
    Rule,
    /// Directly, under `[budgets.outcomes] issue = true`.
    Direct,
}
