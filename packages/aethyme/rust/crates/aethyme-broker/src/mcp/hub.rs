//! The shared MCP hub: one process per host and build that runs one
//! upstream server per key and multiplexes many agents onto it.
//!
//! Discipline (the broker service's, see `docs/architecture/broker-service.md`):
//! - a private 0700 directory `<host state>/mcp/hub/`, a 0600 socket, a
//!   permanent singleton lock held for the hub's life, and a separate startup
//!   lock for whoever launches it ([`super::hub_client`]);
//! - started lazily by `connect`, never at boot and never pre-warmed, fully
//!   detached (its own session, never a child of an agent's process), with an
//!   environment reduced to what it needs;
//! - `transport = "http"` upstreams run on a leased loopback port; the hub
//!   only starts, watches and stops them, and each client talks HTTP to the
//!   server itself as its own session (see [`super::http`]);
//! - socket and lock names carry the build identity, so a hub from a newer
//!   build takes new clients while an older one drains and exits; a live hub
//!   is never killed;
//! - every connection is checked to come from this user (peer credentials),
//!   and connections are capped;
//! - request and response bodies are never logged.
//!
//! Wire protocol on the socket: the client sends one JSON line
//! `{"hub":1,"op":"attach","build",...,"key","argv","cwd","env"}` (or
//! `{"hub":1,"op":"status"}`), the hub answers `{"hub":1,"ok":true}` or
//! `{"hub":1,"ok":false,"reason":...}`. After an accepted attach the client
//! sends its MCP `initialize` and then plain MCP lines; the hub answers the
//! `initialize` from the upstream's cached result, or with one control line
//! `{"aethyme_hub":"fallback","reason":...}` when this client cannot share.
//!
//! The hub initializes every upstream itself, with no client capabilities
//! and its own `clientInfo`, so no server ever sends a client request meant
//! for one agent to another (see [`super::mux`]).
//!
//! Trust: an attach carries the argv, cwd and environment the hub will run,
//! with the privileges of the hub process. That is safe only because the hub
//! was started by the same agent environment as its clients. A hub started
//! outside every sandbox (`serve <directory> --launchd`, the launchd agent)
//! therefore refuses every such attach (`client_commands_refused`) and takes
//! `{"hub":1,"op":"attach_by_name","build","name","scope","repo_root"}`
//! instead: it refuses a sandboxed or foreign peer, loads the configuration
//! itself, runs only a trusted entry and recomputes the key (see
//! [`super::hub_trust`]).
//!
//! Lifecycle: an upstream stops [`HubConfig::idle_timeout`] after its last
//! client leaves; the hub exits when it has had no upstream for
//! [`HubConfig::empty_grace`] (before its first attach,
//! [`HubConfig::startup_grace`]). A crashed upstream fails its in-flight
//! requests with a retryable error, restarts with exponential backoff (1 s
//! to 60 s), is initialized again and announces `tools/list_changed`; client
//! requests arriving meanwhile are held until it is ready. Five crashes
//! within five minutes, or an upstream that cannot be registered as a host
//! lease, mark the key unhealthy for ten minutes, during which clients start
//! private servers and front-door clients are refused. An initialize that did
//! not answer in time does so for thirty seconds only. On SIGTERM, SIGINT
//! or SIGHUP the hub stops every upstream process group before exiting; each
//! upstream's pid, process group and start time are recorded, and a new hub
//! stops the groups an earlier one left behind (only when pid and start time
//! both match). The lifecycle thread sleeps until its next deadline; the
//! accept loop wakes every [`HubConfig::state_check_every`] only to confirm
//! that its socket is still the one it bound. When the state directory (or
//! the socket) is gone nobody can reach the hub again, so it stops its
//! upstreams and exits instead of running on for hours.

use super::config::HttpAuth;
use super::http;
use super::hub_trust::{ByName, PeerInspector, Resolved, TrustedAttach};
use super::jsonrpc::{self, Kind, read_message};
use super::listen::{self, Listeners};
use super::mux::{Action, ClientId, HUB_INITIALIZE_ID, INVALID_REQUEST, Route, Router};
use super::telemetry::{self, Event};
use crate::file_lock::ExclusiveFileLock;
use crate::service::transport;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fs;
use std::io::{self, BufReader, Write};
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, SyncSender, channel, sync_channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

mod attach_by_name;
mod attach_client_to;
mod attach_http;
mod attach_spec;
mod attach_upstream;
mod audit;
mod client_handle;
mod client_session;
mod connection;
mod dispatch;
mod hello_spec;
mod http_port;
mod idle;
mod initialize;
mod leases;
mod lifecycle_tick;
mod outbox;
mod peer;
mod pending_waiter;
mod process_identity;
mod process_phase;
mod protocol;
mod reap;
mod serve;
mod setup;
mod sibling;
mod signals;
mod spawner;
mod start_http;
mod start_process;
mod start_retry;
mod state;
mod status_report;
mod stop_upstream;
mod tokens;
mod unhealthy;
mod unhealthy_report;
mod upstream_exit;
mod upstream_files;
mod upstream_io;
mod upstream_message;
mod watch_listening;

use attach_by_name::attach_by_name;
use attach_client_to::attach_client_to;
use attach_http::attach_http_client;
use attach_spec::attach_spec;
use attach_upstream::{attach, new_upstream, new_upstream_in};
use client_handle::{ClientHandle, ClientKind};
use client_session::{client_gone, serve_client};
use connection::{handle_connection, hello_reply};
use dispatch::dispatch_request;
use hello_spec::{spec_digest, spec_from_hello};
use http_port::allocate_port;
use idle::lifecycle;
use initialize::{initialized_result, reply_to, send_initialize};
use leases::{register_lease, release_lease};
use lifecycle_tick::{socket_lost, sooner, stop_for_lost_state, wait_readable};
use outbox::Outbox;
#[cfg(any(target_os = "linux", target_os = "android"))]
pub(crate) use peer::peer_uid;
#[cfg(not(any(target_os = "linux", target_os = "android")))]
pub(crate) use peer::peer_uid;
use pending_waiter::PendingWaiter;
use process_identity::ps_column;
pub(crate) use process_identity::{process_start, write_record};
#[cfg(test)]
use process_phase::InvalidStateTransition;
use process_phase::{ProcessEvent, ProcessPhase};
use protocol::{protocol_upstream, valid_protocol};
use reap::liveness;
pub use reap::reap_recorded_upstreams;
pub use serve::serve;
pub use setup::{DEFAULT_MAX_PROTOCOL_UPSTREAMS, HubConfig, HubPaths, build_identity};
use sibling::{attach_client, first_start};
pub use signals::block_signals_for_hub_process;
use signals::{block_termination_signals, spawn_signal_thread};
use spawner::{Spawner, send_signal, upstream_child_setup};
use start_http::start_http_process;
use start_process::start_process;
pub(super) use start_retry::lease_request_name;
#[cfg(test)]
pub(super) use start_retry::start_retry_sleeps;
use start_retry::start_with_retry;
pub use state::KeyCounters;
use state::{Hub, HubState, Init, Lease, Spec, Upstream, UpstreamState};
use status_report::status;
use stop_upstream::stop_upstream;
pub(crate) use tokens::sweep_token_directories;
use tokens::{fresh_token_directory, remove_token_directory};
use unhealthy::{persist_unhealthy, read_unhealthy};
pub(crate) use unhealthy::{unhealthy_for, unhealthy_left};
pub use unhealthy_report::unhealthy_reason;
use upstream_exit::upstream_exited;
use upstream_files::{open_upstream_log, record_upstream};
use upstream_io::{close_overflowed, streams_of, upstream_noise};
use upstream_message::upstream_message;
use watch_listening::{restart_initialize_failed, watch_listening};

const CRASH_WINDOW: Duration = Duration::from_secs(300);
const CRASHES_UNHEALTHY: usize = 5;
pub(crate) const UNHEALTHY_FOR: Duration = Duration::from_secs(600);

/// A first initialize that ran out of time usually means a busy machine, and
/// front-door clients have no private server to fall back to: retry soon.
const SLOW_START_FOR: Duration = Duration::from_secs(30);

/// The whole hello (not each read) must arrive within this long.
const HELLO_TIMEOUT: Duration = Duration::from_secs(2);

const MAX_HELLO_BYTES: usize = 8 * 1024 * 1024;
const FIRST_MESSAGE_TIMEOUT: Duration = Duration::from_secs(60);
const STOP_GRACE: Duration = Duration::from_secs(5);
const LOG_LIMIT: u64 = 8 * 1024 * 1024;

/// Non-JSON upstream stdout lines reach the hub log at most this often.
const NOISE_LOG_INTERVAL: Duration = Duration::from_secs(10);

const MEMORY_SAMPLE_EVERY: Duration = Duration::from_secs(60);

/// Client requests held per upstream while it restarts.
const HELD_LIMIT: usize = 1024;

const RECORDS_DIRECTORY: &str = "upstreams";

/// Loopback ports HTTP upstreams are allocated from (a `tcp_port` lease in
/// the host resource registry).
const HTTP_PORTS: (u16, u16) = (47300, 47799);

const LISTEN_POLL: Duration = Duration::from_millis(100);

/// Unhealthy keys, persisted so the next hub and `connect` honour them.
pub const UNHEALTHY_FILE: &str = "unhealthy.json";

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

const PS_TIMEOUT: Duration = Duration::from_secs(2);

/// An upstream as recorded on disk, so its group can be stopped after the
/// hub that started it died. The owner fields identify that hub.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpstreamRecord {
    pub pid: u32,
    pub process_group: u32,
    /// The upstream's session at spawn.
    pub session: u32,
    pub started: String,
    pub owner_pid: u32,
    pub owner_started: String,
    pub build: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Liveness {
    Alive,
    Dead,
    Unknown,
}

/// What reaping found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReapReport {
    /// Process groups signalled (their owner hub was dead).
    pub stopped: Vec<u32>,
    /// Records left alone: their owner hub still runs, or its liveness could
    /// not be established.
    pub owner_alive: usize,
    pub owner_unknown: usize,
    /// Dead owner and dead leader: members cannot be proven, so nothing is
    /// signalled; the record is forgotten.
    pub leader_gone: usize,
    /// The leader is alive but no longer leads the recorded group: left.
    pub group_mismatch: usize,
    /// Unreadable or older-format records past [`STALE_RECORD`]: deleted,
    /// never acted on.
    pub stale_removed: usize,
}

/// Records nobody can read are deleted once this old.
const STALE_RECORD: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Debug, Clone, Serialize, Deserialize)]
struct UnhealthyMark {
    until_ms: u64,
    reason: String,
}

/// Serializes read-modify-write of the unhealthy marks across hubs.
const UNHEALTHY_LOCK: &str = "unhealthy.lock";

/// Counts open connections; refuses past the cap.
struct ConnectionSlot<'a>(&'a AtomicUsize);

/// What happened to one client request.
enum Dispatch {
    Handled,
    /// The client cannot keep up (or the upstream queue is full): close it.
    Overflow(&'static str),
}

/// Attempts at starting one upstream before it is marked unhealthy.
const MAX_START_ATTEMPTS: u32 = 4;

/// Sleep budget of the retries on the first-start path. A client is waiting
/// on the hello reply there and gives up after `ATTACH_BUDGET` (2 s), so the
/// retries must finish well inside it; the restart path has no waiting client
/// and keeps the full ladder.
pub(super) const FIRST_START_RETRY_BUDGET: Duration = Duration::from_millis(1500);

const TOKENS_DIRECTORY: &str = "tokens";
const TOKEN_OWNER_FILE: &str = "owner.json";

/// The hub that owns a `tokens/<pid>` directory.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct TokenOwner {
    pub pid: u32,
    pub started: String,
}

#[cfg(test)]
mod process_phase_tests {
    use super::{Instant, InvalidStateTransition, ProcessEvent, ProcessPhase};

    #[test]
    fn illegal_transitions_preserve_phase_and_stop_is_terminal() {
        use ProcessEvent::{Exited, Installed};
        use ProcessPhase::{Backoff, Running, Starting, Stopped};
        let now = Instant::now();
        for (from, installed, exited) in [
            (Starting, Some(Running(now)), None),
            (Running(now), None, Some(Backoff)),
            (Backoff, Some(Running(now)), None),
            (Stopped, None, None),
        ] {
            for (event, expected) in [(Installed(now), installed), (Exited, exited)] {
                let mut phase = from;
                let result = phase.apply(event);
                if let Some(to) = expected {
                    assert_eq!(result, Ok(()));
                    assert_eq!(phase, to);
                } else {
                    assert_eq!(result, Err(InvalidStateTransition { from, event }));
                    assert_eq!(phase, from);
                }
            }
            let mut phase = from;
            phase.stop();
            phase.stop();
            assert_eq!(phase, Stopped);
        }
    }
}
