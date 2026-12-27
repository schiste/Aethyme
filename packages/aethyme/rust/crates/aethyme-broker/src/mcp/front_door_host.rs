//! The front door on a real host: the trusted-server resolver, the
//! processes and hub attachments behind it, and `aethyme mcp front-door`.
//!
//! The server set is the host's `<host state>/mcp/services.toml` (a file the
//! owner edits; repository entries are never served) restricted to
//! `mode = "shared"` entries. [`HostResolver`] is the narrow seam
//! ([`TrustedServerResolver`]) a stronger trust model plugs into.
//!
//! - A shared **stdio** server is reached through the hub's multiplexer
//!   ([`HubConnector`]): each HTTP session is one hub client of the single
//!   upstream.
//! - A shared **stdio** server with `front_door_upstream = "process"`
//!   (Playwright's default) is run by the front door as one process per
//!   HTTP session ([`ProcessConnector`]): its own process group, no TCP
//!   port, stopped when the session ends or goes idle.
//! - A shared **http** server is run by the front door itself
//!   ([`ManagedProcess`]): argv from the entry with `{port}` replaced by a
//!   free loopback port, in its own process group, listener ownership
//!   verified, stopped after an idle period. Without an upstream bearer
//!   (`http_auth = "none"`, which needs `http_unauthenticated = true`) its
//!   port is open to every local process: an explicit opt-in that
//!   `front-door status` warns about.
//!
//! Commands: `serve` (foreground), `start` (idempotent, detached, on
//! demand), `status`, `stop`, `token path|rotate`.

use super::checkouts::GitCheckouts;
use super::config::{self, HttpAuth, Mode, Sources, Transport};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::ffi::OsString;
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use super::front_door::{
    DEFAULT_PORT, FrontDoor, FrontDoorConfig, HttpUpstream, STATE_FILE, STATUS_PATH, STATUS_SCHEMA,
    ServerLaunch, StdioChannel, StdioConnector, StopHandle, TOKEN_ENV, TokenStore,
    TrustedServerResolver, UpstreamAddr,
};

use super::hub_client;
use super::jsonrpc::{read_json_message, read_message};
use super::key::{self, Caller, Plan};
use super::listen::{self, Listeners};
use crate::exit_status;

mod hub_connector;
mod hub_fallback;
mod managed_process;
mod options;
mod process_connect;
mod process_connector;
mod query;
mod recorded;
mod resolver;
mod run;
mod run_serve;
mod run_start;
mod run_status;
mod run_stop;
mod session_drop;
mod session_process;
mod signals;
mod start_wait;
mod trusted_resolver;
mod upstream_process;
mod verify;

use hub_connector::Connected;
pub use hub_connector::HubConnector;
pub(super) use hub_connector::HubFailure;
#[cfg(test)]
pub(super) use hub_fallback::or_private;
pub use managed_process::ManagedProcess;
use options::{json_requested, mcp_directory, parse_options, report_error};
pub use process_connector::ProcessConnector;
use query::new_session;
pub use query::query_status;
use recorded::{process_facts, read_state, recorded_port};
pub use resolver::HostResolver;
pub use run::run;
use run_serve::run_serve;
pub(super) use run_start::run_start;
use run_status::{print_state, run_status};
pub(super) use run_stop::run_stop;
use session_drop::open_capped_log;
use session_process::{PrivateSlot, SessionProcess};
use signals::{spawn_signal_thread, write_state};
pub use start_wait::canonical_name;
use start_wait::{lock, start_wait, stop_unanswered_child};
pub use trusted_resolver::http_identity;
#[cfg(test)]
pub(super) use verify::{is_front_door_command, verify_front_door};
use verify::{port_is_held, verify_live};

pub const USAGE: &str = "\
  aethyme mcp front-door start|status|stop [--port <n>] [--json]
      One fixed loopback HTTP endpoint (default 127.0.0.1:47290) for every
      shared server: agents use `url = http://127.0.0.1:<port>/mcp/<name>`
      with the host bearer token and no per-agent process. `start` is
      idempotent and detached (run it on demand, for example from a login
      item); `status` shows the pid, port, counters and each server; `stop`
      sends SIGTERM to the verified front door. Binds loopback only, refuses
      requests without or with a wrong token, any Origin header and a Host
      that is not the endpoint, and serves only mode = \"shared\" entries of
      the host's services.toml (a client never chooses a command).
  aethyme mcp front-door serve [--port <n>]
      Internal: the foreground server `start` launches.
  aethyme mcp front-door token path|rotate [--json]
      `path` prints the 0600 token file (<host state>/mcp/front-door.token);
      `rotate` replaces the token: a running front door uses the new one at
      once, clients must be given it (`export AETHYME_MCP_TOKEN=$(cat <path>)`
      for env-based entries, or `aethyme mcp repair --front-door --apply` for
      entries that carry it literally).
";

const ATTACH_BUDGET: Duration = Duration::from_secs(10);
const FAILURE_BACKOFF: Duration = Duration::from_secs(5);
const LOG_LIMIT: u64 = 8 * 1024 * 1024;
const START_WAIT: Duration = Duration::from_secs(10);

/// Overrides [`START_WAIT`], in milliseconds. A test makes `start` give up
/// at once to prove that a timed-out start leaves no server behind.
const START_WAIT_ENV: &str = "AETHYME_MCP_FRONT_DOOR_START_WAIT_MS";

// ---------------------------------------------------------------------------
// Stdio: one process per HTTP session

const PROCESS_INITIALIZE_BUDGET: Duration = Duration::from_secs(30);
