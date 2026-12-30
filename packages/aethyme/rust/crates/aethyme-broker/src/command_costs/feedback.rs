//! Notes to an agent about its expensive commands.
//!
//! The watcher leaves a note in a file named after the agent's process. The
//! hook after a tool call takes it. A note can come one tool call late, and
//! may be about a subagent's command: they share the process.

use super::words::{median, memory, time};
use super::{CommandCost, advice};
use std::collections::HashMap;
use std::path::Path;

/// From here a command is worth a note.
const EXPENSIVE_MIB: u64 = 1024;
const EXPENSIVE_CPU_MS: u64 = 300_000;
/// The same command is mentioned again after this, or if it grew by half.
const REPEAT_MS: i64 = 2 * 3_600_000;
const FOLDER: &str = "command-feedback";

/// What each agent was told: when, and the peak then.
#[derive(Debug, Default)]
pub(super) struct Notes {
    told: HashMap<(i64, String), (i64, u64)>,
}

impl Notes {
    /// The note for `cost`, if it is expensive and news to this agent.
    pub(super) fn about(
        &mut self,
        agent_pid: i64,
        cost: &CommandCost,
        host_mib: u64,
        history: impl FnOnce() -> Vec<CommandCost>,
    ) -> Option<String> {
        if cost.peak_mib < EXPENSIVE_MIB && cost.cpu_ms < EXPENSIVE_CPU_MS {
            return None;
        }
        self.told
            .retain(|_, (at, _)| cost.ended_ms - *at < REPEAT_MS);
        let key = (agent_pid, cost.command.clone());
        if self
            .told
            .get(&key)
            .is_some_and(|(_, peak)| cost.peak_mib * 2 < peak * 3)
        {
            return None;
        }
        self.told.insert(key, (cost.ended_ms, cost.peak_mib));
        let earlier: Vec<CommandCost> = history()
            .into_iter()
            .filter(|run| run.command == cost.command && run.repository == cost.repository)
            .collect();
        let mut note = format!(
            "Aethyme measured a command this agent ran, `{}`: up to {} of memory ({}% of this \
             computer), {} of processor time in {}.",
            cost.command,
            memory(cost.peak_mib),
            cost.peak_mib * 100 / host_mib.max(1),
            time(cost.cpu_ms),
            time(cost.wall_ms),
        );
        if !earlier.is_empty() {
            note.push_str(&format!(
                " Usual peak over {} earlier runs: {}.",
                earlier.len(),
                memory(median(earlier.iter().map(|run| run.peak_mib).collect()))
            ));
        }
        for suggestion in advice::suggestions(cost, &earlier, host_mib).iter().take(2) {
            note.push(' ');
            note.push_str(suggestion);
        }
        note.push_str(
            " If the script belongs to your task, improve it and compare; otherwise mention it \
             in your report. All commands: aethyme broker advanced resources costs",
        );
        Some(note)
    }
}

/// Add `note` to what waits for `agent_pid`, and drop notes nobody took.
pub(super) fn leave(directory: &Path, agent_pid: i64, note: &str) -> std::io::Result<()> {
    let folder = directory.join(FOLDER);
    std::fs::create_dir_all(&folder)?;
    for entry in std::fs::read_dir(&folder)?.flatten() {
        let old = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .is_ok_and(|at| at.elapsed().is_ok_and(|age| age.as_secs() > 3_600));
        if old {
            std::fs::remove_file(entry.path())?;
        }
    }
    let path = folder.join(agent_pid.to_string());
    let waiting = std::fs::read_to_string(&path).unwrap_or_default();
    // Two at most: the newest matter.
    let last = waiting.lines().last().map(|line| format!("{line}\n"));
    std::fs::write(path, format!("{}{note}\n", last.unwrap_or_default()))
}

/// Take the notes that wait for the agent running this hook.
pub(crate) fn take_for_caller() -> Option<String> {
    let directory = crate::host_state::default_host_state_dir()?;
    // Nearly always empty, and then the process table is not read.
    std::fs::read_dir(directory.join(FOLDER))
        .ok()?
        .next()?
        .ok()?;
    let _span = crate::phase_telemetry::span("hook_command_feedback");
    let table = crate::session_holder::ProcessTable::snapshot()?;
    let agent = table.agent_root(i64::from(std::process::id()))?;
    take(&directory, agent.pid)
}

pub(super) fn take(directory: &Path, agent_pid: i64) -> Option<String> {
    let path = directory.join(FOLDER).join(agent_pid.to_string());
    let text = std::fs::read_to_string(&path).ok()?;
    // Not shown if it cannot be removed: it would be shown after every call.
    std::fs::remove_file(path).ok()?;
    Some(text.trim_end().to_owned())
}
