//! A small fake MCP server speaking streamable HTTP, for `aethyme mcp`
//! tests. Each HTTP client gets its own session (`Mcp-Session-Id`), as an
//! isolated server would.
//!
//! - `POST /mcp` `initialize`: a new session, answered as JSON.
//! - any other `POST /mcp` request: answered as a chunked SSE stream (a
//!   progress notification, then `{"session", "text": <pid>}`). A
//!   `tools/call` of `plain` gets the same reply as JSON; `hang` answers
//!   only after 30 seconds; `forget` forgets every session (they expire).
//!   A request without a known session gets 404.
//! - notifications and responses: 202.
//! - `GET /mcp`: 405 (no server-initiated stream). `DELETE /mcp`: ends the
//!   session.
//! - With a token configured, a request without `Authorization: Bearer
//!   <token>` gets 401.
//!
//! Test binaries run it in a child by re-executing themselves with
//! `--exact` on a test that calls [`run_from_env`].

use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::Mutex;
use std::sync::atomic::AtomicU64;

#[cfg(unix)]
mod hubs;
mod request;
mod serve;

#[cfg(unix)]
pub use hubs::stop_hubs;
pub use serve::{run_from_env, spawn_in_process};

/// The variable that asks a test process to become the fake server.
pub const FAKE_SERVER_ENV: &str = "AETHYME_TEST_FAKE_MCP_HTTP";
/// The bearer token the server requires, when set.
pub const TOKEN_ENV: &str = "AETHYME_TEST_FAKE_MCP_TOKEN";
/// The address it binds (default `127.0.0.1`).
pub const BIND_ENV: &str = "AETHYME_TEST_FAKE_MCP_BIND";
/// When set, the token is read from the file named by the argument after
/// this flag (for `bearer_file` entries; `--skip` suits a libtest binary,
/// which takes it with a value).
pub const TOKEN_FILE_FLAG_ENV: &str = "AETHYME_TEST_FAKE_MCP_TOKEN_FILE_FLAG";
/// The status line for a request without the token (default
/// `401 Unauthorized`), e.g. `404 Not Found` for a server that does not
/// clearly reject it.
pub const UNAUTHENTICATED_STATUS_ENV: &str = "AETHYME_TEST_FAKE_MCP_UNAUTHENTICATED_STATUS";

/// How the fake server runs.
#[derive(Debug, Clone)]
pub struct FakeOptions {
    pub bind: IpAddr,
    pub token: Option<String>,
    pub unauthenticated_status: String,
}

impl Default for FakeOptions {
    fn default() -> Self {
        Self {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            token: None,
            unauthenticated_status: "401 Unauthorized".into(),
        }
    }
}

struct Sessions {
    known: Mutex<HashSet<String>>,
    next: AtomicU64,
}
