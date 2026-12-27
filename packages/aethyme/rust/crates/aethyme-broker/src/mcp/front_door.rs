//! The MCP front door: one fixed loopback HTTP endpoint (streamable HTTP) in
//! front of every shared MCP server, so agents use a plain URL entry and no
//! per-agent bridge process stays alive.
//!
//! ```text
//! agent --HTTP, Authorization: Bearer <host token>--> /mcp/<server>
//!   stdio upstream (the hub's multiplexer):  one HTTP session = one hub client
//!   HTTP upstream (a browser server):        proxied; one upstream session per
//!                                            HTTP session, on a port only the
//!                                            front door knows
//! ```
//!
//! Security, in the order a request meets it:
//! - **Loopback only.** [`FrontDoor::bind`] refuses any address that is not a
//!   loopback address.
//! - **`Host` and `Origin`.** A request whose `Host` is not this endpoint
//!   (DNS rebinding) or that carries an `Origin` header (a browser page) is
//!   refused before anything else.
//! - **A per-user bearer token**, read from [`TOKEN_FILE`] under the host
//!   state directory on every request (so a rotation applies at once). The
//!   file must be a regular file, owned by this user, mode `0600`, holding 64
//!   hex digits, or every request is refused. The comparison is constant
//!   time ([`constant_time_eq`]). A missing or wrong token gets 401 and
//!   counts as `mcp_front_door_auth_refused`.
//! - **A trusted server set.** The server a path names is looked up through a
//!   [`TrustedServerResolver`]; a client never supplies a command, argument
//!   or environment. An unknown name is 404 and nothing runs.
//!
//! Sessions: for a stdio upstream the front door issues its own
//! `Mcp-Session-Id` (128 random bits) at `initialize` and keeps the hub
//! connection that session owns; a session id works only on the path it was
//! made for. For an HTTP upstream the upstream's own session ids pass
//! through, so each HTTP session is its own upstream session (with a
//! `--isolated` Playwright that is one `BrowserContext` per session). A
//! `GET` event stream is offered for HTTP upstreams that offer one; stdio
//! upstreams answer 405 (no server-initiated stream), as the hub's
//! multiplexer never forwards a request meant for one agent to another.
//!
//! The upstream process of an HTTP server is started on the first request,
//! on an ephemeral loopback port that only the front door passes on, and
//! stopped after [`FrontDoorConfig::upstream_idle`] without a request. A
//! server with no authentication option of its own (Playwright) listens on
//! that port without a token: the port is not advertised, is owned by the
//! front door's process group (checked), and is reachable only by a local
//! process that scans loopback ports. `front-door status` reports such a
//! server as `upstream_authenticated: false`.
//!
//! Telemetry: per-request spans `mcp_front_door_route` and
//! `mcp_front_door_resolve` (recorded when a command runs the door in
//! process), and lines in `<host state>/mcp/events.jsonl` (`command =
//! "front-door"`) for session opens and refusals, upstream starts, failures
//! and stops, with per-phase milliseconds. Counters are in `front-door
//! status`. No request body, header value, path or token is recorded.

use super::http::{self, DEFAULT_PATH, Target};
use super::jsonrpc::{self, Kind, MAX_MESSAGE_BYTES, read_message};
use super::open_files;
use super::telemetry::{self, Event};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

mod authorize;
mod bind;
mod config;
mod connection;
mod dispatch;
mod events;
mod launch;
mod open_session;
mod proxy;
mod proxy_once;
mod read_request;
mod reap;
mod request;
mod respond;
mod round_trip;
mod serve;
mod shutdown;
mod state;
mod status;
mod stdio;
mod token_store;
mod token_write;
mod upstream;
mod util;

use authorize::{precheck, valid_server_name};
pub use config::FrontDoorConfig;
use connection::handle_connection;
use dispatch::dispatch;
use open_session::open_session;
use proxy::proxy_request;
use proxy_once::proxy_once;
use read_request::{read_request, reason_phrase};
use reap::reap_loop;
use request::{Refusal, Request, refusal};
use respond::{answered, respond, respond_json, write_head};
use round_trip::round_trip;
use state::{Counters, Launched, Shared, StdioSession};
pub use state::{FrontDoor, StopHandle};
use status::{new_session_id, status_json};
use stdio::{stdio_request, write_line};
pub use token_store::TokenStore;
pub use upstream::{
    HttpUpstream, ServerLaunch, StdioChannel, StdioConnector, TrustedServerResolver, UpstreamAddr,
};
pub use util::constant_time_eq;
use util::{elapsed_ms, lock};

/// The port the front door listens on unless told otherwise.
pub const DEFAULT_PORT: u16 = 47290;

/// The token file, under `<host state>/mcp/`.
pub const TOKEN_FILE: &str = "front-door.token";

/// Written by a running front door: its pid and port.
pub const STATE_FILE: &str = "front-door.json";

/// The variable the generated agent entries read the token from.
pub const TOKEN_ENV: &str = "AETHYME_MCP_TOKEN";

/// The authenticated status endpoint.
pub const STATUS_PATH: &str = "/front-door/status";

pub const STATUS_SCHEMA: &str = "aethyme.mcp-front-door-status/v1";

/// Path prefix of the per-server endpoints.
pub const MCP_PREFIX: &str = "/mcp/";

const TOKEN_HEX_LEN: usize = 64;
const MAX_HEAD_BYTES: usize = 64 * 1024;
const MAX_HEADERS: usize = 100;
const MAX_CONNECTIONS: usize = 128;
const MAX_SESSIONS: usize = 256;
const READ_TIMEOUT: Duration = Duration::from_secs(30);
const WRITE_TIMEOUT: Duration = Duration::from_secs(30);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(300);
const EVENT_THROTTLE: Duration = Duration::from_secs(10);
const SERVER_NAME_MAX: usize = 64;
