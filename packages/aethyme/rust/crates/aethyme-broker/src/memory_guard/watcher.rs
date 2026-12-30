//! The watcher: one per host, alive while agents run commands.

use super::paused_state::{GuardState, Paused};
use super::policy::{Action, Policy};
use super::{journal, processes, service, signals, thresholds};
use std::path::Path;
use std::time::Duration;

/// The watcher ends this long after the last agent command.
const IDLE_AFTER: Duration = Duration::from_secs(15 * 60);

/// Watch memory until no agent has run a command for a while. Returns at
/// once when another watcher runs.
pub(crate) fn watch() {
    let Some(directory) = crate::host_state::default_host_state_dir() else {
        return;
    };
    // A hook asking whether a watcher runs holds the lock for an instant.
    let lock = (0..5).find_map(|attempt| {
        std::thread::sleep(Duration::from_millis(attempt * 40));
        service::take_lock(&directory)
    });
    if lock.is_none() {
        return;
    }
    let binary = service::binary_identity();
    let Some(host_memory_mib) = processes::host_memory_mib() else {
        return;
    };
    let mut policy = Policy::new(host_memory_mib);
    let mut notified_ms = 0;
    let mut costs = crate::command_costs::Recorder::default();
    loop {
        let Some(available) = thresholds::available_pct() else {
            return;
        };
        let mut state = GuardState::load(&directory);
        if state.forget_ended() {
            crate::warn_unrecorded("record ended processes", state.save(&directory));
        }
        if state.paused.is_empty()
            && (service::idle_for(&directory) > IDLE_AFTER || service::binary_identity() != binary)
        {
            return;
        }
        if thresholds::now_ms() >= state.hold_until_ms {
            let action = policy.tick(available, &state.paused, || {
                processes::large_agent_processes(&state.paused)
            });
            apply(&directory, &mut state, action, available, &mut notified_ms);
        }
        costs.tick(&directory, host_memory_mib);
        let calm = available >= 40 && state.paused.is_empty();
        std::thread::sleep(Duration::from_secs(if calm { 3 } else { 1 }));
    }
}

/// Carry one decision out. A pause is recorded before the signal, so a
/// watcher that dies in between leaves no unknown stopped process.
pub(super) fn apply(
    directory: &Path,
    state: &mut GuardState,
    action: Action,
    available: u32,
    notified_ms: &mut i64,
) {
    match action {
        Action::Wait => {}
        Action::Pause(victims) => {
            let now = thresholds::now_ms();
            let known = state.paused.len();
            state
                .paused
                .extend(victims.into_iter().map(|victim| Paused {
                    pid: victim.pid,
                    start: victim.start,
                    program: victim.program,
                    footprint_mib: victim.footprint_mib,
                    paused_at_ms: now,
                }));
            if state.save(directory).is_err() {
                state.paused.truncate(known);
                return;
            }
            let added = state.paused.split_off(known);
            for process in added {
                let stopped = signals::signal(process.pid, process.start, true).is_ok();
                let event = if stopped { "paused" } else { "pause_failed" };
                journal::record(
                    directory,
                    event,
                    available,
                    &process.program,
                    process.footprint_mib,
                );
                if stopped {
                    state.paused.push(process);
                }
            }
            crate::warn_unrecorded("record paused processes", state.save(directory));
            if state.paused.len() > known && now - *notified_ms > 60_000 {
                *notified_ms = now;
                let names: Vec<&str> = state.paused[known..]
                    .iter()
                    .map(|process| process.program.as_str())
                    .collect();
                journal::notify(&names);
            }
        }
        Action::Resume(process) => resume(directory, state, &process, available),
    }
}

/// Continue one process and forget it. A process that ended is forgotten too.
pub(super) fn resume(directory: &Path, state: &mut GuardState, process: &Paused, available: u32) {
    let continued = signals::signal(process.pid, process.start, false).is_ok();
    if !continued && signals::is_running(process.pid, process.start) {
        journal::record(
            directory,
            "resume_failed",
            available,
            &process.program,
            process.footprint_mib,
        );
        return;
    }
    state.paused.retain(|other| other != process);
    crate::warn_unrecorded("record a continued process", state.save(directory));
    journal::record(
        directory,
        "resumed",
        available,
        &process.program,
        process.footprint_mib,
    );
}
