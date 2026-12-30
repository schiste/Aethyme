//! What the rehearsed rule would have got right and wrong.

use super::heavy::HEAVY_MIB;
use super::rehearsal::Rehearsed;
use super::{CommandCost, log, place};
use std::collections::BTreeSet;

/// A run starts at most this long after its hook: a person may be asked first.
const STARTS_WITHIN_MS: i64 = 120_000;
/// The clock of a process start and ours may differ a little.
const CLOCK_MS: i64 = 2_000;
/// A younger command without a record may still run.
const PENDING_MS: i64 = 30 * 60_000;

/// One version of the rule against what happened.
#[derive(Debug, Default, Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct Score {
    /// Would have been sent to the queue, and used 1 GB or more.
    pub(crate) heavy: usize,
    /// Would have been sent to the queue for nothing.
    pub(crate) light: usize,
    /// Used 1 GB or more without a slot, and would not have been sent.
    pub(crate) missed: usize,
    /// Took a slot in a way the command line does not show.
    pub(crate) already_queued: usize,
    /// Too recent to tell.
    pub(crate) pending: usize,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct QueueRehearsal {
    /// Send a command that was heavy in any recent run.
    pub(crate) ever: Score,
    /// Send a command that was heavy in at least half of them.
    pub(crate) usually: Score,
}

/// The last `days` (0 for all), of this repository unless `everywhere`.
pub(crate) fn queue_rehearsal(days: i64, everywhere: bool) -> Option<QueueRehearsal> {
    let directory = crate::host_state::default_host_state_dir()?;
    let now = crate::clock::epoch_ms();
    let since = match days {
        0 => 0,
        days => now.saturating_sub(days.saturating_mul(86_400_000)),
    };
    let here = place::repository(&std::env::current_dir().ok()?)
        .map(|path| path.to_string_lossy().into_owned());
    let wanted = |repository: &Option<String>| everywhere || *repository == here;
    let mut rows: Vec<Rehearsed> = log::load(&directory, log::REHEARSAL);
    // Before the first one, nothing was rehearsed and nothing can be missed.
    let since = since.max(rows.first()?.at_ms);
    rows.retain(|row| row.at_ms >= since && wanted(&row.repository));
    let mut costs: Vec<CommandCost> = log::load(&directory, log::COSTS);
    costs.retain(|run| wanted(&run.repository));
    let usual: Vec<Rehearsed> = rows.iter().filter(|row| row.usually).cloned().collect();
    Some(QueueRehearsal {
        ever: score(&rows, &costs, since, now),
        usually: score(&usual, &costs, since, now),
    })
}

fn started(run: &CommandCost) -> i64 {
    run.ended_ms - i64::try_from(run.wall_ms).unwrap_or(0)
}

/// Runs from before `since` do not count: nothing was rehearsed for them.
pub(super) fn score(rows: &[Rehearsed], costs: &[CommandCost], since: i64, now: i64) -> Score {
    let mut score = Score::default();
    let mut matched = BTreeSet::new();
    for row in rows {
        let window = row.at_ms - CLOCK_MS..row.at_ms + STARTS_WITHIN_MS;
        let run = costs.iter().enumerate().find(|(at, run)| {
            run.command == row.command
                && run.repository == row.repository
                && window.contains(&started(run))
                && !matched.contains(at)
        });
        match run {
            Some((at, run)) => {
                matched.insert(at);
                match (run.queued, run.peak_mib >= HEAVY_MIB) {
                    (true, _) => score.already_queued += 1,
                    (false, true) => score.heavy += 1,
                    (false, false) => score.light += 1,
                }
            }
            None if now - row.at_ms < PENDING_MS => score.pending += 1,
            // Too small and short for a record, or it never ran.
            None => score.light += 1,
        }
    }
    score.missed = costs
        .iter()
        .enumerate()
        .filter(|(at, run)| {
            started(run) >= since - CLOCK_MS
                && run.peak_mib >= HEAVY_MIB
                && !run.queued
                && !matched.contains(at)
        })
        .count();
    score
}
