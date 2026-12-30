//! What the commands agents start cost, and telling the agents.
//!
//! The memory watcher ([`crate::memory_guard`]) already looks at every process
//! an agent started. It also measures them here, one record per shell command,
//! so an agent can see what its scripts use without instrumenting them:
//!
//! - [`Recorder`] turns readings of the process table into finished commands;
//! - [`feedback`] hands an agent a note when one of its commands was expensive;
//! - [`report`] summarises the records by command;
//! - [`rehearse`] notes which commands a rule would send to the shared queue,
//!   without refusing any, and [`queue_rehearsal`] says how often it was right;
//! - [`measure`] runs one command and measures it closely, for a comparison
//!   before and after a change.
//!
//! Records stay in the host state directory. They hold the program and script
//! name only: no arguments, inline code or task text.

mod advice;
mod children;
mod feedback;
mod heavy;
mod label;
mod log;
mod measure;
mod measurements;
mod place;
mod readings;
mod recorder;
mod rehearsal;
mod rehearsal_report;
mod report;
mod unqueued;
pub(crate) mod words;

#[cfg(test)]
mod measure_tests;
#[cfg(test)]
mod rehearsal_tests;
#[cfg(test)]
mod tests;

pub(crate) use feedback::take_for_caller as take_feedback;
pub(crate) use measure::measure;
pub(crate) use measurements::{Measurement, Phase, history, keep};
pub(crate) use recorder::Recorder;
pub(crate) use rehearsal::rehearse;
pub(crate) use rehearsal_report::{Score, queue_rehearsal};
pub(crate) use report::{CommandSummary, report};

/// One finished command.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct CommandCost {
    pub(crate) ended_ms: i64,
    /// The main checkout the command worked in, when it worked in one.
    pub(crate) repository: Option<String>,
    /// The step that used the most memory, as program and script name.
    pub(crate) command: String,
    /// The process that used the most memory in that step.
    pub(crate) largest: String,
    pub(crate) largest_mib: u64,
    /// The most all its processes used together.
    pub(crate) peak_mib: u64,
    pub(crate) processes: u32,
    pub(crate) cpu_ms: u64,
    pub(crate) wall_ms: u64,
    /// It held a slot of the shared queue.
    pub(crate) queued: bool,
}
