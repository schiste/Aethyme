//! When to pause and when to continue: no system calls, so a recorded memory
//! curve can be replayed through it.

use super::paused_state::Paused;
use super::processes::Candidate;
use super::thresholds::{BUSY_BELOW_PCT, EXHAUSTED_BELOW_PCT, SHORT_BELOW_PCT};

/// Processes paused in one tick: enough to stop a fast fall.
const PAUSES_PER_TICK: usize = 4;
/// Consecutive calm ticks before one process continues.
const CALM_TICKS: u32 = 3;
/// Ticks after which one process continues although memory is short, if none
/// runs: paused work keeps its memory, so something has to finish.
const STALLED_TICKS: u32 = 5;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Action {
    Wait,
    Pause(Vec<Candidate>),
    Resume(Paused),
}

#[derive(Debug)]
pub(super) struct Policy {
    /// A single process above this is itself the problem.
    runaway_mib: u64,
    short: u32,
    calm: u32,
    stalled: u32,
}

impl Policy {
    pub(super) fn new(host_memory_mib: u64) -> Self {
        Self {
            runaway_mib: host_memory_mib / 2,
            short: 0,
            calm: 0,
            stalled: 0,
        }
    }

    /// One tick, about a second apart. `running` lists the large processes
    /// agents started that are not paused; it is read only when needed.
    pub(super) fn tick(
        &mut self,
        available: u32,
        paused: &[Paused],
        running: impl Fn() -> Vec<Candidate>,
    ) -> Action {
        let count = |on: bool, ticks: u32| if on { ticks + 1 } else { 0 };
        self.short = count(available < SHORT_BELOW_PCT, self.short);
        self.calm = count(available >= BUSY_BELOW_PCT, self.calm);
        self.stalled = count(!paused.is_empty(), self.stalled);
        if available < EXHAUSTED_BELOW_PCT || self.short >= 2 {
            let victims = self.choose(running());
            if !victims.is_empty() {
                return Action::Pause(victims);
            }
        }
        let calm = self.calm >= CALM_TICKS;
        if !calm && self.stalled < STALLED_TICKS {
            return Action::Wait;
        }
        (self.calm, self.stalled) = (0, 0);
        let next = paused
            .iter()
            .filter(|process| calm || process.footprint_mib <= self.runaway_mib)
            .min_by_key(|process| process.start);
        match next {
            Some(process) if calm || running().is_empty() => Action::Resume(process.clone()),
            _ => Action::Wait,
        }
    }

    /// The largest processes, except the one that has run longest: it is the
    /// closest to finishing and giving its memory back, and with the others
    /// paused the system can move their memory aside for it. Only a runaway
    /// is never spared.
    pub(super) fn choose(&self, mut running: Vec<Candidate>) -> Vec<Candidate> {
        let spared = running
            .iter()
            .enumerate()
            .filter(|(_, process)| process.footprint_mib <= self.runaway_mib)
            .min_by_key(|(_, process)| process.start)
            .map(|(at, _)| at);
        if let Some(at) = spared {
            running.remove(at);
        }
        running.sort_by_key(|process| std::cmp::Reverse(process.footprint_mib));
        running.truncate(PAUSES_PER_TICK);
        running
    }
}
