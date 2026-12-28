//! `connect`'s side of the hub: find or start the hub, attach, and bridge
//! the agent's stdio to the hub socket.
//!
//! Everything that can fail before the agent's first message is read ends in
//! [`Attach::Private`], and `connect` execs a private server as before (no
//! extra process). Once the `initialize` line has been read from stdin it
//! cannot be pushed back, so a later refusal (another protocol version, an
//! upstream that cannot be shared, no answer within the budget) ends in
//! [`Attach::Replay`]: `connect` then runs the private server as a child and
//! hands it that line followed by the rest of stdin.

use super::config::{HttpAuth, Scope};
use super::http::{BridgeOptions, Ended};
use super::hub::{HubPaths, build_identity};
use super::jsonrpc::{self, read_message};
use super::key::Plan;
use crate::file_lock::ExclusiveFileLock;
use crate::service::transport;
use serde_json::{Value, json};
use std::io::{self, BufReader, Read, Stdin, Write};
use std::os::unix::net::{SocketAddr, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::{Duration, Instant};

mod attach_http;
mod attach_stdio;
mod connect_socket;
mod hub_socket;
mod launch;
mod open_attach;
#[cfg(test)]
mod safety_tests;

pub use attach_http::{HttpAttach, attach_http};
pub use attach_stdio::{attach, replay_private};
pub use connect_socket::query_status;
use connect_socket::{connect_or_start, wait_for_socket};
pub use hub_socket::hub_directory;
use hub_socket::remaining;
pub use launch::{hub_environment, launch};
pub(crate) use open_attach::open_attach;

/// How long `connect` waits for a hub to answer before starting privately.
pub const ATTACH_BUDGET: Duration = Duration::from_secs(2);

/// How long the hub may take to answer the first `initialize` (it may start
/// the upstream server first).
pub const INITIALIZE_BUDGET: Duration = Duration::from_secs(30);

const POLL: Duration = Duration::from_millis(25);

/// How an attach ended.
pub enum Attach {
    /// The session ran through the hub and is over.
    Done(u8),
    /// Nothing was read from stdin: start a private server by exec.
    Private(String),
    /// The `initialize` line was read: run a private server as a child and
    /// replay it, then the rest of stdin.
    Replay {
        reason: String,
        consumed: Vec<u8>,
        input: BufReader<Stdin>,
    },
}

/// How `connect` names a server to a hub that resolves configuration itself
/// (the launchd hub): a name, the scope it expects and the checkout it works
/// in. Never a command: that hub refuses those.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ByNameRoute {
    pub name: String,
    pub scope: Scope,
    pub repo_root: Option<PathBuf>,
    pub from_worktree: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::hub_trust::ByName;

    #[test]
    fn the_by_name_hello_names_a_server_and_carries_no_command() {
        let route = ByNameRoute {
            name: "mordor".into(),
            scope: Scope::Repository,
            repo_root: Some(PathBuf::from("/work/repo")),
            from_worktree: true,
        };
        let hello = route.hello();
        let fields: Vec<&str> = hello
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        for forbidden in ["argv", "cwd", "env", "key", "path", "auth", "transport"] {
            assert!(!fields.contains(&forbidden), "{forbidden} in {hello}");
        }
        // The hub's parser takes exactly what the client sends.
        let parsed = ByName::from_hello(&hello).unwrap();
        assert_eq!(parsed.name, "mordor");
        assert_eq!(parsed.scope, Some(Scope::Repository));
        assert_eq!(parsed.repo_root, Some(PathBuf::from("/work/repo")));
        assert!(parsed.from_worktree);
        let bare = ByNameRoute {
            repo_root: None,
            scope: Scope::Host,
            ..route
        };
        assert!(bare.hello().get("repo_root").is_none());
    }
}
