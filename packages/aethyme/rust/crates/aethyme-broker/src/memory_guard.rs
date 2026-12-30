//! Keeping agent-started work from exhausting the host's memory.
//!
//! On 2026-12-28 fifteen test processes, all started by one agent session,
//! grew to 26 GB on a 16 GB Mac and it restarted. No command ran through the
//! broker, so no limit applied. Three layers now cover that case:
//!
//! - capacity that follows memory admits less as memory runs out
//!   ([`crate::resources`]);
//! - the pre-tool hook refuses a test or build while memory is short
//!   ([`before_command`]);
//! - a watcher pauses the largest agent-started processes when memory is
//!   almost gone and continues them one at a time ([`watch`]). It recognises
//!   them by ancestry, so a script nobody wrapped is covered too.
//!
//! All of them read the share of memory still available. The kernel's own
//! pressure level reports a warning with half of the memory available, and
//! turns critical too late.

mod heavy_command;
mod hook_check;
mod journal;
mod may_pause;
mod paused_state;
mod policy;
mod processes;
mod service;
mod signals;
mod status;
mod thresholds;
mod watcher;

#[cfg(test)]
mod tests;

pub(crate) use hook_check::{Verdict, before_command};
pub(crate) use processes::host_memory_mib;
pub(crate) use status::{Status, resume_all, status};
pub(crate) use thresholds::{BUSY_BELOW_PCT, EXHAUSTED_BELOW_PCT, STOP_BELOW_PCT, available_pct};
pub(crate) use watcher::watch;
