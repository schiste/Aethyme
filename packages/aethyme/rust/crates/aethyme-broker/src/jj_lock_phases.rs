//! Where a JJ command's time goes: waiting for JJ's own lock, synchronizing
//! with Git, or its own work.
//!
//! JJ prints when it asks for and gets each file lock at log level `info`
//! (`jj_local_util::lock`). The broker turns on only those lines
//! ([`LOG_FILTER`]), reads them from the command's stderr and records:
//!
//! - `jj_git_lock_wait`: waiting for `git_import_export.lock`, which JJ takes
//!   for every command of a colocated workspace;
//! - `jj_git_sync`: under that lock, from taking a working-copy lock until
//!   asking for the lock of an operation: the snapshot, importing HEAD or
//!   refs, and the export that opens every linked worktree. A command that
//!   records no operation counts until its end, as nothing marks where the
//!   export stops and its own read begins.
//!
//! What is left of `jj_command` is the command's own work. A JJ that words
//! these lines differently records nothing.

use std::time::Duration;

/// Value of `JJ_LOG` for a broker command, when the caller set none.
pub(crate) const LOG_FILTER: &str = "jj_local_util::lock=info";
const TARGET: &str = "jj_local_util::lock";
const DAY_MICROS: u64 = 24 * 3_600 * 1_000_000;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Phases {
    pub(crate) git_lock_wait: Option<Duration>,
    pub(crate) git_sync: Option<Duration>,
}

/// Record the phases of one command and return its stderr without the lines
/// asked for here.
pub(crate) fn record_and_strip(stderr: &str, finished_micros: u64) -> String {
    let phases = parse(stderr, finished_micros);
    if let Some(wait) = phases.git_lock_wait {
        crate::phase_telemetry::add("jj_git_lock_wait", wait);
    }
    if let Some(sync) = phases.git_sync {
        crate::phase_telemetry::add("jj_git_sync", sync);
    }
    stderr
        .lines()
        .filter(|line| !line.contains(TARGET))
        .collect::<Vec<_>>()
        .join("\n")
}

/// `finished_micros` is when the command ended, in microseconds of the UTC day.
pub(crate) fn parse(stderr: &str, finished_micros: u64) -> Phases {
    let mut phases = Phases::default();
    let mut asked = None;
    let mut locked = false;
    // When the working-copy lock was last taken, with no operation since.
    let mut since_checkout = None;
    for line in stderr.lines().filter(|line| line.contains(TARGET)) {
        let Some(at) = time_of_day(line) else {
            continue;
        };
        let asking = line.contains("Attempting to lock");
        if line.contains("git_import_export.lock") {
            if asking {
                asked = Some(at);
            } else if let Some(since) = asked.take() {
                let wait = between(since, at);
                phases.git_lock_wait = Some(phases.git_lock_wait.unwrap_or_default() + wait);
                locked = true;
            }
        } else if line.contains("working_copy.lock") {
            since_checkout = (locked && !asking).then_some(at);
        } else if line.contains("op_heads")
            && asking
            && let Some(since) = since_checkout.take()
        {
            let sync = between(since, at);
            phases.git_sync = Some(phases.git_sync.unwrap_or_default() + sync);
        }
    }
    if phases.git_sync.is_none() {
        phases.git_sync = since_checkout.map(|since| between(since, finished_micros));
    }
    phases
}

fn between(since: u64, until: u64) -> Duration {
    Duration::from_micros((until + DAY_MICROS - since) % DAY_MICROS)
}

/// Microseconds of the UTC day in the first `...THH:MM:SS.ffffffZ` of `line`.
fn time_of_day(line: &str) -> Option<u64> {
    let (_, rest) = line.split_once('T')?;
    let (clock, _) = rest.split_once('Z')?;
    let mut parts = clock.splitn(3, ':');
    let hours: u64 = parts.next()?.parse().ok()?;
    let minutes: u64 = parts.next()?.parse().ok()?;
    let (seconds, fraction) = parts.next()?.split_once('.')?;
    let seconds: u64 = seconds.parse().ok()?;
    let micros: u64 = format!("{fraction:0<6}").get(..6)?.parse().ok()?;
    Some(((hours * 60 + minutes) * 60 + seconds) * 1_000_000 + micros)
}

#[cfg(test)]
mod tests;
