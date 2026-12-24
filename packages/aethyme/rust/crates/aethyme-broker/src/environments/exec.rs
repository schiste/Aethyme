//! How environment commands run (#1210).
//!
//! Every command a profile declares runs as `sh -c` from the worktree root
//! with a **cleared** environment: only a short allowlist (`PATH`, `HOME`, ...)
//! is inherited, plus the names a component lists in `pass_env`, plus the
//! `AETHYME_ENV_*` variables and the component's literal `env`. Secrets in the
//! caller's shell therefore never leak into a dev server by accident.
//!
//! Hooks (`provision`, `destroy`, `stop`, `build`, ...) run to completion
//! inside a process group this call owns, under a deadline, and their output
//! is appended to the component log. A hook may hand data to later hooks by
//! printing one JSON object on a line starting with `AETHYME_RECEIPT `; the
//! last such line wins.

use super::logs::{LogRun, tail};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

mod cache_log;
mod environment;
mod errors;
mod hook;
mod output;
mod pinned_hook;

pub use environment::{command, environment_variables};
pub(crate) use errors::io;
pub use hook::{run_hook, run_hook_until};
use output::append_partial_output;
pub use output::parse_receipt;
pub(crate) use output::{append_log, log_tail};
pub(crate) use pinned_hook::run_hook_in_directory_fd;

pub const RECEIPT_PREFIX: &str = "AETHYME_RECEIPT ";

pub const RECEIPT_MAX_BYTES: usize = 16 * 1024;

pub const DEFAULT_HOOK_TIMEOUT: Duration = Duration::from_secs(600);

/// Most bytes kept from one stream of one hook run.
const HOOK_OUTPUT_LIMIT: usize = 4 * 1024 * 1024;

/// Inherited from the caller. Everything else must be named in `pass_env`.
pub const INHERITED_VARIABLES: &[&str] = &[
    "PATH", "HOME", "USER", "LOGNAME", "LANG", "LC_ALL", "LC_CTYPE", "TMPDIR", "SHELL", "TERM",
];

#[derive(Debug, thiserror::Error)]
pub enum DriverError {
    #[error("{what}: {source}")]
    Io {
        what: String,
        source: std::io::Error,
    },
    #[error("{label} exited with {exit}; last log lines:\n{tail}")]
    HookFailed {
        label: String,
        exit: String,
        tail: String,
        /// Where this run's output starts in its log (#1522).
        log: Option<LogRun>,
    },
    #[error(
        "{label} did not finish within {seconds}s; raise the component's hook_timeout_seconds if it needs longer"
    )]
    Timeout {
        label: String,
        seconds: u64,
        log: Option<LogRun>,
    },
    /// Stopped on purpose before it finished (#1366): a preemptible
    /// prebuild that yielded to foreground work.
    #[error("{label} was stopped: {reason}")]
    Preempted { label: String, reason: String },
    #[error("{label} printed an invalid receipt: {reason}")]
    InvalidReceipt { label: String, reason: String },
    #[error("{component} exited right after start; last log lines:\n{tail}")]
    StartExited { component: String, tail: String },
    #[error("{component} did not become healthy within {seconds}s: {last}")]
    Unhealthy {
        component: String,
        seconds: u64,
        last: String,
    },
    #[error(
        "{component}: the recorded process or container cannot be proven to be ours ({detail}); nothing was signalled"
    )]
    Unproven { component: String, detail: String },
    #[error("container engine: {0}")]
    Engine(String),
    #[error("{0}")]
    Unsupported(String),
}

/// Values only known once leases are granted and hooks have run.
#[derive(Debug, Clone, Default)]
pub struct Bindings {
    pub namespace: String,
    pub worktree: PathBuf,
    /// Host port per listening component.
    pub ports: BTreeMap<String, u16>,
    /// Receipt per component that has one.
    pub receipts: BTreeMap<String, Value>,
    /// Template id per component whose template was ensured (#1219).
    pub template_ids: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HookOutcome {
    pub receipt: Option<Value>,
}

pub(crate) trait HookLog {
    fn append(&mut self, text: &str) -> std::io::Result<()>;
    fn tail(&mut self, lines: usize) -> std::io::Result<Vec<String>>;
}
