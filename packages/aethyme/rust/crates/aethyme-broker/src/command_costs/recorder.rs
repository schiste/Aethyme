//! Following commands from reading to reading.

use super::readings::{Reading, running_commands};
use super::{CommandCost, feedback, heavy, log, place, unqueued};
use std::collections::HashMap;
use std::path::Path;

/// A command below all of these is not worth a record.
const MIN_PEAK_MIB: u64 = 256;
const MIN_CPU_MS: u64 = 2_000;
const MIN_WALL_MS: u64 = 10_000;

/// The commands running now, and what each used so far.
#[derive(Debug, Default)]
pub(crate) struct Recorder {
    running: HashMap<(i64, u64), (i64, CommandCost)>,
    notes: feedback::Notes,
}

impl Recorder {
    /// Take one reading, record what ended since the last one and leave the
    /// agent a note about anything expensive.
    pub(crate) fn tick(&mut self, directory: &Path, host_mib: u64) {
        let Some(table) = crate::session_holder::ProcessTable::snapshot() else {
            return;
        };
        let now = crate::clock::epoch_ms();
        let readings = running_commands(&table);
        unqueued::publish(directory, &readings, host_mib, now);
        let ended = self.observe(readings, now, |pid| {
            place::repository(&place::working_directory(pid)?)
                .map(|path| path.to_string_lossy().into_owned())
        });
        for (agent_pid, cost) in ended {
            let note = self.notes.about(agent_pid, &cost, host_mib, || {
                let mut runs: Vec<CommandCost> = log::load(directory, log::COSTS);
                runs.retain(|run| run.ended_ms > now - 7 * 86_400_000);
                runs
            });
            crate::warn_unrecorded(
                "record a command's cost",
                log::append(directory, log::COSTS, &cost),
            );
            crate::warn_unrecorded("learn a heavy command", heavy::learn(directory, &cost));
            if let Some(note) = note {
                let left = feedback::leave(directory, agent_pid, &note);
                crate::warn_unrecorded("leave a note about a command's cost", left);
            }
        }
    }

    /// Merge `readings` in. Returns the commands that ended, with their agent.
    pub(super) fn observe(
        &mut self,
        readings: Vec<Reading>,
        now: i64,
        repository: impl Fn(i64) -> Option<String>,
    ) -> Vec<(i64, CommandCost)> {
        let seen: Vec<(i64, u64)> = readings.iter().map(|reading| reading.shell).collect();
        for reading in readings {
            let started_ms = i64::try_from(reading.shell.1 / 1_000).unwrap_or(now);
            let (_, cost) = self.running.entry(reading.shell).or_insert_with(|| {
                let empty = CommandCost {
                    ended_ms: now,
                    repository: None,
                    command: String::new(),
                    largest: String::new(),
                    largest_mib: 0,
                    peak_mib: 0,
                    processes: 0,
                    cpu_ms: 0,
                    wall_ms: 0,
                    queued: false,
                };
                (reading.agent_pid, empty)
            });
            cost.ended_ms = now;
            cost.wall_ms = u64::try_from(now - started_ms).unwrap_or(0);
            cost.cpu_ms = cost.cpu_ms.max(reading.cpu_ms);
            cost.processes = cost.processes.max(reading.processes);
            cost.queued |= reading.queued;
            let higher = reading.mib > cost.peak_mib;
            cost.peak_mib = cost.peak_mib.max(reading.mib);
            if let Some((command, largest)) = reading.names
                && (higher || cost.command.is_empty())
            {
                if command != cost.command || cost.repository.is_none() {
                    cost.repository = repository(reading.largest_pid).or(cost.repository.take());
                }
                cost.command = command;
                cost.largest = largest;
                cost.largest_mib = reading.largest_mib;
            }
        }
        self.running
            .extract_if(|shell, _| !seen.contains(shell))
            .map(|(_, ended)| ended)
            .filter(|(_, cost)| {
                !cost.command.is_empty()
                    && (cost.peak_mib >= MIN_PEAK_MIB
                        || cost.cpu_ms >= MIN_CPU_MS
                        || cost.wall_ms >= MIN_WALL_MS)
            })
            .collect()
    }
}
