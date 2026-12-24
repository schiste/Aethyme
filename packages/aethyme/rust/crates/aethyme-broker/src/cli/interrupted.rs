//! Command metrics for commands that never return: interrupted (`SIGINT`) or
//! terminated (`SIGTERM`, `SIGHUP`, an agent's tool timeout).
//!
//! The command runner writes its `command-metrics.jsonl` row after the command
//! returns, so a command killed by a signal used to leave no row at all: a
//! `submit` stopped three times after sitting an hour in one step left no
//! trace in any repository's metrics. While a recording command runs, this
//! module catches those three signals, writes the row the runner would have
//! written (exit `128 + signal`, the spans accumulated so far including the
//! time of the spans still open, and an `interrupted` field naming the
//! signal and the open spans), then restores the default disposition and
//! re-raises the signal, so the process still dies of it: the exit status a
//! parent sees, and what happens to children, are unchanged.
//!
//! The handler only records the signal and writes one byte to a pipe; a
//! watcher thread does the work. The flush is bounded ([`FLUSH_BUDGET`]): it
//! polls rather than waits for any lock the interrupted thread may hold, and
//! when the budget runs out the signal is re-raised whether or not the row
//! was written. A second signal while the row is being written kills at once.
//!
//! The same watcher keeps a heartbeat for a long command: every
//! [`HEARTBEAT_INTERVAL`] it writes `.aethyme/run/commands/<pid>.json` (the
//! command, its start, the spans open now), removed when the command ends, so
//! a stalled command can be attributed while it is still running.
//!
//! A signal that was ignored when the command started (`nohup`) stays
//! ignored, and a disposition someone else installed is left alone. A thread
//! that blocks these signals itself (a supervised `resources run` waiting for
//! them with `sigwait`) keeps receiving them: the watcher blocks them too, so
//! the handler only runs where the default action would have.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, Instant};

mod context;
mod heartbeat;
mod noting;
mod row;
#[cfg(unix)]
mod unix;

use context::main_root_for;
use context::session_flag;
use context::signal_name;
#[cfg(unix)]
use heartbeat::heartbeat_interval;
#[cfg(unix)]
use heartbeat::remove_heartbeat;
use heartbeat::remove_quietly;
#[cfg(unix)]
use heartbeat::write_heartbeat;
pub(super) use noting::note_repository;
pub(super) use noting::note_session;
use row::lock_within;
use row::open_elapsed_json;
use row::open_spans_json;
#[cfg(unix)]
use row::write_interrupted_row;

/// Longest an interrupted command spends writing its row before it dies.
#[cfg_attr(not(unix), allow(dead_code))]
const FLUSH_BUDGET: Duration = Duration::from_secs(2);

/// Longest the row waits for the shared metrics append lock (held exclusively
/// only by a GC trim) before appending without it, as every command does.
#[cfg_attr(not(unix), allow(dead_code))]
const APPEND_LOCK_BUDGET: Duration = Duration::from_millis(500);

/// How often a running command refreshes its heartbeat file.
#[cfg_attr(not(unix), allow(dead_code))]
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(30);

/// Overrides [`HEARTBEAT_INTERVAL`] in milliseconds (at least 50).
#[cfg_attr(not(unix), allow(dead_code))]
const HEARTBEAT_INTERVAL_ENV: &str = "AETHYME_COMMAND_HEARTBEAT_MS";

/// Holds a command inside the `test_command_hold` span for this many
/// milliseconds before it runs: the seam the interrupted-metrics tests stop.
const TEST_HOLD_ENV: &str = "AETHYME_TEST_COMMAND_HOLD_MS";

/// Heartbeat files, relative to the main checkout.
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) const HEARTBEAT_DIR: &str = ".aethyme/run/commands";

/// What the watcher needs to write a running command's row from another
/// thread: the runner keeps the rest in thread-locals.
#[cfg_attr(not(unix), allow(dead_code))]
struct Running {
    args: Vec<String>,
    started: Instant,
    started_unix_ms: i64,
    recorder: crate::phase_telemetry::Recorder,
    output_before: u64,
    cwd: Option<PathBuf>,
    /// The heartbeat file once one was written, removed when the command ends.
    heartbeat: Option<PathBuf>,
    /// The main checkout, resolved once, by the watcher, when first needed.
    main_root: Option<PathBuf>,
}

static RUNNING: Mutex<Option<Running>> = Mutex::new(None);

const NO_SESSION: i64 = i64::MIN;

static SESSION: AtomicI64 = AtomicI64::new(NO_SESSION);

static REPOSITORY: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Catches the termination signals while alive; see the module docs.
pub(super) struct Scope {
    #[cfg(unix)]
    handlers: Option<unix::Handlers>,
}

/// Start covering a command that will write a metrics row. A command that
/// would not write one (`command_metric_enabled` is false) is not covered:
/// read-only inspection stays telemetry-free even when interrupted.
pub(super) fn enter(
    args: &[String],
    started: Instant,
    recorder: &crate::phase_telemetry::Recorder,
) -> Option<Scope> {
    if !super::telemetry::command_metric_enabled(
        args,
        super::telemetry::output_measurement_opted_in(),
        false,
    ) {
        return None;
    }
    let started_unix_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64);
    SESSION.store(NO_SESSION, Ordering::Relaxed);
    if let Ok(mut repository) = REPOSITORY.lock() {
        *repository = None;
    }
    let running = Running {
        args: args.to_vec(),
        started,
        started_unix_ms,
        recorder: recorder.clone(),
        output_before: crate::cli_output::process_emitted_bytes(),
        cwd: std::env::current_dir().ok(),
        heartbeat: None,
        main_root: None,
    };
    *RUNNING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(running);
    Some(Scope {
        #[cfg(unix)]
        handlers: unix::Handlers::install(),
    })
}

impl Drop for Scope {
    fn drop(&mut self) {
        // A caught signal owns the end of this process: the command returning
        // (say, because its foreground child died of the same Ctrl-C) must not
        // write a normal row or exit normally before the watcher re-raises.
        #[cfg(unix)]
        if self.handlers.is_some() && unix::caught() {
            unix::await_raise();
        }
        #[cfg(unix)]
        drop(self.handlers.take());
        let running = RUNNING
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some(path) = running.and_then(|running| running.heartbeat) {
            remove_quietly(&path);
        }
    }
}

/// The test seam: hold inside the `test_command_hold` span when asked to.
/// With [`TEST_HOLD_RETURNS_ENV`] set, a caught signal ends the hold at once,
/// as a command returns when its child dies of the same Ctrl-C.
#[cfg_attr(not(unix), allow(unused_variables))]
pub(super) fn test_hold() {
    let Some(millis) = std::env::var(TEST_HOLD_ENV)
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
    else {
        return;
    };
    let returns_on_signal = std::env::var_os(TEST_HOLD_RETURNS_ENV).is_some();
    let _span = crate::phase_telemetry::span("test_command_hold");
    let until = Instant::now() + Duration::from_millis(millis);
    while Instant::now() < until {
        #[cfg(unix)]
        if returns_on_signal && unix::caught() {
            return;
        }
        std::thread::sleep(
            Duration::from_millis(10).min(until.saturating_duration_since(Instant::now())),
        );
    }
}

/// Test seam: delays the interrupted row this many milliseconds, so the
/// command's own return races the flush deterministically.
#[cfg_attr(not(unix), allow(dead_code))]
const TEST_FLUSH_DELAY_ENV: &str = "AETHYME_TEST_INTERRUPT_FLUSH_DELAY_MS";

/// Test seam: see [`test_hold`].
const TEST_HOLD_RETURNS_ENV: &str = "AETHYME_TEST_COMMAND_HOLD_RETURNS_ON_SIGNAL";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_flag_stops_at_the_wrapped_command() {
        let args = |values: &[&str]| values.iter().map(|v| v.to_string()).collect::<Vec<_>>();
        assert_eq!(
            session_flag(&args(&["submit", "--session", "12"])),
            Some(12)
        );
        assert_eq!(
            session_flag(&args(&["exec", "--", "--session", "12"])),
            None
        );
        assert_eq!(session_flag(&args(&["submit", "--session", "x"])), None);
    }

    #[test]
    fn open_elapsed_keeps_the_longest_per_name() {
        let open = [
            crate::phase_telemetry::OpenSpan {
                name: "gate_run",
                elapsed: Duration::from_millis(9),
            },
            crate::phase_telemetry::OpenSpan {
                name: "subprocess_other",
                elapsed: Duration::from_millis(4),
            },
            crate::phase_telemetry::OpenSpan {
                name: "subprocess_other",
                elapsed: Duration::from_millis(7),
            },
        ];
        assert_eq!(
            open_elapsed_json(&open),
            serde_json::json!({"gate_run": 9, "subprocess_other": 7})
        );
        assert_eq!(
            open_spans_json(&open),
            serde_json::json!(["gate_run", "subprocess_other", "subprocess_other"])
        );
    }
}
