//! The host supervisor: `aethyme env supervise` (#1222).
//!
//! Environments outlive the command that starts them. Something must keep
//! running to parent dev servers, renew leases, park idle environments and
//! answer wake requests, and the broker has no daemon. This is that process:
//! one per host user, started on demand by commands that need it, and gone
//! once nothing does.
//!
//! - **Singleton.** `run` holds an exclusive OS lock (`supervisor.lock`) for its
//!   whole life; a second instance exits immediately. Concurrent `ensure`
//!   callers serialise on a separate `spawn.lock` so they start one process
//!   between them, never several.
//! - **Observed, not probed.** `status` reads `supervisor.json` and checks the
//!   recorded process identity. It never try-locks `supervisor.lock`: a probe
//!   that briefly holds the lock would make a supervisor starting at that
//!   moment believe another one runs, and exit.
//! - **Lingers, then exits.** After `linger` with no environment that needs
//!   supervision, it exits on its own.
//! - **Replaced with its executable.** An update swaps the binary under a
//!   running supervisor, which would otherwise keep the old code (and none
//!   of the new services) for as long as anything needs it. It watches its
//!   own executable and, once the file has changed and settled, exits with
//!   [`ExitReason::Replaced`]; `aethyme env supervise` then starts the
//!   successor from the new file.
//! - **Degraded mode.** Without a supervisor, foreground commands still work;
//!   only background behaviour (idle parking, wake on request) stops, and
//!   `env status` says `supervisor: absent`.

use super::identity::ProcessIdentity;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::Duration;

mod config;
mod exit_reasons;
mod records;
mod run_loop;
mod services;
mod signals;
mod spawn;
#[cfg(test)]
mod spawn_tests;
mod status;

use exit_reasons::describe_exit;
use records::{publish, record_exit, withdraw};
use run_loop::now_ms;
pub use run_loop::run;
pub use signals::install_signal_handlers;
pub use spawn::{ensure_running, ensure_running_self};
pub use status::status;

pub const SUPERVISOR_LOCK: &str = "supervisor.lock";

pub const SPAWN_LOCK: &str = "spawn.lock";

pub const SUPERVISOR_STATE: &str = "supervisor.json";

pub const SUPERVISOR_LOG: &str = "supervisor.log";

pub const SUPERVISOR_EXIT: &str = "supervisor-exit.json";

pub const DEFAULT_LINGER: Duration = Duration::from_secs(300);

pub const DEFAULT_TICK: Duration = Duration::from_secs(15);

const SPAWN_WAIT: Duration = Duration::from_secs(5);

/// Test and operator overrides, read only by the supervisor process itself.
pub const LINGER_ENV: &str = "AETHYME_ENV_SUPERVISOR_LINGER_SECONDS";

pub const TICK_ENV: &str = "AETHYME_ENV_SUPERVISOR_TICK_MS";

#[derive(Debug, Clone)]
pub struct SupervisorConfig {
    /// `<host state>/environments`.
    pub root: PathBuf,
    pub linger: Duration,
    pub tick: Duration,
    /// The file this supervisor runs, watched for replacement. `None`
    /// (tests, or an unreadable path) never ends the supervisor.
    pub executable: Option<PathBuf>,
}

/// What the filesystem says about an executable: enough to tell one
/// installed build from the next without reading it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ExecutableStamp {
    len: u64,
    modified: Option<std::time::SystemTime>,
    #[cfg(unix)]
    file: (u64, u64),
}

/// Notices that the running executable was replaced on disk.
///
/// An installer removes and rewrites the file, so one differing reading may
/// be a half-written binary. The replacement counts only once two
/// consecutive readings agree with each other and differ from the start.
#[derive(Debug)]
pub struct ExecutableWatch {
    path: PathBuf,
    started: ExecutableStamp,
    candidate: Option<ExecutableStamp>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SupervisorRecord {
    pub identity: ProcessIdentity,
    pub started_at_ms: i64,
    pub version: String,
}

/// Written by a supervisor as it exits (#1521), so `env status` can say why
/// none is running: an idle exit is expected, a crash is not.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExitRecord {
    pub pid: i32,
    pub version: String,
    pub started_at_ms: i64,
    /// `None` when the supervisor left no exit record: it was killed, it
    /// crashed hard, or the host restarted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exited_at_ms: Option<i64>,
    pub reason: String,
}

/// The reason recorded for a supervisor whose process is gone but that
/// never wrote an exit record.
pub const UNRECORDED_EXIT: &str =
    "exited without recording a reason (killed, crashed, or the host restarted)";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SupervisorStatus {
    /// `running`, `absent`, or `unproven` (a record exists but its process
    /// cannot be shown to be the supervisor that wrote it).
    pub state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pid: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started_at_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// When absent: how the last supervisor ended, if known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_exit: Option<ExitRecord>,
    /// When running: this binary's version, if the supervisor runs another.
    /// It keeps running the old code until it exits on its own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub installed_version: Option<String>,
}

/// One unit of supervisor work. Lifecycle issues add work here; the
/// supervisor itself only owns the lock, the record, the cadence and linger.
pub trait SupervisorWork {
    /// Do one tick of work and say whether supervision is still needed.
    fn tick(&mut self) -> TickOutcome;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TickOutcome {
    pub needs_supervisor: bool,
}

/// Several units of work hosted by the one supervisor. Each is ticked on
/// every round, and the supervisor stays up while any of them needs it. A new
/// background service is added here; it does not get a process of its own.
pub struct Services(pub Vec<Box<dyn SupervisorWork>>);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExitReason {
    /// Another supervisor holds the lock.
    AlreadyRunning,
    /// Nothing needed supervision for the linger period.
    Linger,
    /// The caller's stop condition (tests) fired.
    Stopped,
    /// SIGTERM, SIGINT or SIGHUP, once [`install_signal_handlers`] ran.
    Signal,
    /// The executable was replaced on disk; a successor should be started.
    Replaced,
}

/// The last terminating signal received, 0 for none.
static SIGNALLED: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

/// The default work: watch the store and stay up while any environment
/// needs supervision. A store that cannot be read counts as "needed", so a
/// transient error never makes the supervisor walk away from running
/// environments.
pub struct StoreWatch {
    pub store_path: PathBuf,
}
