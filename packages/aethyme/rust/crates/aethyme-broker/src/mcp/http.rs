//! `transport = "http"`: bridge an agent's stdio to a streamable-HTTP MCP
//! server on loopback.
//!
//! Only what the bridge needs from the MCP streamable-HTTP transport is
//! implemented: each stdin message is POSTed (`Accept: application/json,
//! text/event-stream`); a JSON reply or every `data:` event of an SSE reply
//! goes to stdout; `202 Accepted` carries nothing. The `Mcp-Session-Id` the
//! server returns on `initialize` (and the negotiated `MCP-Protocol-Version`)
//! are sent with every later request, so each bridge is one HTTP session
//! and no ids are rewritten. After `initialize` a `GET` stream is opened for
//! server-initiated messages when the server offers one (405 means none).
//! At the end the session is ended with `DELETE`.
//!
//! The server is reached over plain HTTP/1.1 on `127.0.0.1` only, one
//! connection per request (`Connection: close`), with `Authorization:
//! Bearer` when the entry has a token and never an `Origin` header. Every
//! reply read has an idle deadline, and header lines, bodies and SSE events
//! are bounded by [`MAX_MESSAGE_BYTES`]. When the server ends the session
//! (404 or 401 once initialized) or the caller signals that the server is
//! gone, every request still waiting is answered with a retryable error and
//! the bridge ends at once, so the agent sees its server end.

use super::config::HttpAuth;
use super::jsonrpc::{self, Kind, MAX_MESSAGE_BYTES, read_message};
use super::key::Plan;
use super::listen::{self, Listeners};
use serde_json::Value;
use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::os::fd::AsFd;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

mod bridge;
mod bridge_types;
mod chunked;
mod client;
mod ports;
mod post;
mod private;
mod probe;
mod ready;
mod session;
mod session_state;
mod sse;
mod token;
mod urls;

pub use bridge::bridge;
pub use bridge_types::{BridgeOptions, Ended, Output, stdout_output};
use chunked::{Chunked, read_line_capped, too_large};
use client::read_body;
pub use client::{Response, request};
pub use ports::{free_port, new_token, port_free};
use post::{listen_stream, post};
pub use private::run_private;
pub(crate) use private::stop_child;
pub use probe::{Probe, probe_token, probe_verdict};
pub use ready::wait_owned;
#[cfg(test)]
use ready::wait_owned_within;
use session::{Session, Shared, lock};
pub use sse::sse_messages;
pub use token::{TokenDelivery, deliver_token};
pub use urls::{Target, parse_url, url, with_port};

/// The path an HTTP entry is served on unless it sets `http_path`.
pub const DEFAULT_PATH: &str = "/mcp";

/// The variable an HTTP upstream finds its port in (besides `{port}` in
/// its argv).
pub const PORT_ENV: &str = "AETHYME_MCP_PORT";

/// How long a reply may stay silent before the request fails retryably.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(300);

/// How long a server may take to listen on its port.
pub const LISTEN_TIMEOUT: Duration = Duration::from_secs(30);

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const WRITE_TIMEOUT: Duration = Duration::from_secs(30);
const READY_POLL: Duration = Duration::from_millis(100);

/// How many times readiness looks again after the two listener snapshots
/// raced before refusing. The race resolves by the next poll, so a verdict
/// still inconsistent after these is persistent (a listing that hides the
/// server's sockets) and refused well inside [`LISTEN_TIMEOUT`].
pub(crate) const TRANSIENT_RETRIES: u32 = 5;

const DRAIN_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_IN_FLIGHT: usize = 64;
const MAX_LINE: usize = 64 * 1024;
const MAX_HEADERS: usize = 128;

/// The refusal for a server that answers without its token.
pub const TOKEN_NOT_ENFORCED: &str = "token_not_enforced:server_ignores_token";

/// The file a `bearer_file` token is written to, inside `directory`.
pub const TOKEN_FILE: &str = "token";

/// The refusal when a server neither clearly rejects nor clearly accepts
/// a request without its token.
pub const TOKEN_PROBE_INCONCLUSIVE: &str =
    "token_probe_inconclusive:server_did_not_clearly_reject_an_unauthenticated_request";

/// The protocol version the probe declares.
const PROBE_PROTOCOL: &str = "2025-06-18";

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// Run `wait_owned_within` over a scripted sequence of verdicts (the
    /// last repeats); the result and how many observations it took.
    fn readiness(within: Duration, script: &[Listeners]) -> (Result<(), String>, usize) {
        let mut seen = 0;
        let result = wait_owned_within(
            within,
            || {
                seen += 1;
                script[(seen - 1).min(script.len() - 1)].clone()
            },
            || None,
        );
        (result, seen)
    }

    fn raced(why: &str) -> Listeners {
        Listeners::Inconsistent(why.into())
    }

    #[test]
    fn readiness_retries_a_snapshot_race_and_accepts_only_a_later_ours() {
        for why in [listen::LISTING_EMPTY, listen::COUNT_MISMATCH] {
            assert_eq!(
                readiness(LISTEN_TIMEOUT, &[raced(why), Listeners::Ours]),
                (Ok(()), 2)
            );
            assert_eq!(
                readiness(
                    LISTEN_TIMEOUT,
                    &[Listeners::None, raced(why), raced(why), Listeners::Ours]
                ),
                (Ok(()), 4)
            );
        }
        // A race that ends in someone else's listener is refused, not used.
        assert_eq!(
            readiness(
                LISTEN_TIMEOUT,
                &[raced(listen::LISTING_EMPTY), Listeners::NotOurs]
            ),
            (Err("listener_not_ours".into()), 2)
        );
    }

    #[test]
    fn readiness_refuses_every_other_verdict_at_once() {
        // One observation each: no wait, whatever time is left.
        for (verdict, reason) in [
            // An empty `netstat` table (an agent sandbox) is not a race.
            (
                Listeners::Unverifiable(listen::LISTING_EMPTY.into()),
                "listener_unverifiable:listener_listing_empty",
            ),
            (
                Listeners::Unverifiable("lsof_failed".into()),
                "listener_unverifiable:lsof_failed",
            ),
            (Listeners::NotOurs, "listener_not_ours"),
            (Listeners::NotLoopback, "not_loopback"),
        ] {
            assert_eq!(
                readiness(LISTEN_TIMEOUT, &[verdict, Listeners::Ours]),
                (Err(reason.into()), 1)
            );
        }
    }

    #[test]
    fn a_persistent_race_ends_unverifiable_well_before_the_timeout() {
        let started = Instant::now();
        let (result, seen) = readiness(LISTEN_TIMEOUT, &[raced(listen::LISTING_EMPTY)]);
        assert_eq!(
            result,
            Err("listener_unverifiable:listener_listing_empty".into())
        );
        assert_eq!(seen, TRANSIENT_RETRIES as usize + 1);
        assert!(started.elapsed() < LISTEN_TIMEOUT / 4);
        // At the deadline a race still reports what it is, not a timeout.
        assert_eq!(
            readiness(Duration::ZERO, &[raced(listen::COUNT_MISMATCH)]),
            (
                Err("listener_unverifiable:listener_count_mismatch".into()),
                1
            )
        );
        assert_eq!(
            readiness(Duration::ZERO, &[Listeners::None]),
            (Err("listen_timeout".into()), 1)
        );
        assert_eq!(
            wait_owned_within(
                LISTEN_TIMEOUT,
                || raced(listen::LISTING_EMPTY),
                || Some("exit status: 1".into())
            ),
            Err("exited_before_listening:exit status: 1".into())
        );
    }

    #[test]
    fn urls_ports_and_placeholders() {
        assert_eq!(
            with_port(&["server".into(), "--port={port}".into()], 47123),
            vec!["server".to_string(), "--port=47123".to_string()]
        );
        let target = parse_url("http://127.0.0.1:47123/mcp").unwrap();
        assert_eq!(target.address.port(), 47123);
        assert_eq!(target.path, "/mcp");
        assert!(parse_url("http://example.invalid:80/mcp").is_none());
        assert!(parse_url("https://127.0.0.1:1/mcp").is_none());
        let directory = tempfile::tempdir().unwrap();
        let (argv, env) = deliver_token(
            &HttpAuth::BearerFile {
                flag: "--token-file".into(),
            },
            Some("secret-value"),
            directory.path(),
        )
        .unwrap();
        assert_eq!(env, None);
        assert_eq!(argv[0], "--token-file");
        assert!(!argv.iter().any(|element| element.contains("secret-value")));
        let file = std::path::PathBuf::from(&argv[1]);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "secret-value");
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            deliver_token(
                &HttpAuth::BearerEnv {
                    name: "TOKEN".into()
                },
                Some("t"),
                directory.path(),
            )
            .unwrap(),
            (Vec::new(), Some(("TOKEN".to_string(), "t".to_string())))
        );
        assert_eq!(new_token().unwrap().len(), 64);
    }

    #[test]
    fn only_401_and_403_prove_the_token_is_enforced() {
        let result = [json!({"jsonrpc": "2.0", "id": 1, "result": {}})];
        let error = [json!({"jsonrpc": "2.0", "id": 1, "error": {"code": -32001}})];
        assert_eq!(probe_verdict(401, Some(&[])), Probe::Enforced);
        assert_eq!(probe_verdict(403, None), Probe::Enforced);
        assert_eq!(probe_verdict(200, Some(&result)), Probe::NotEnforced);
        assert_eq!(probe_verdict(202, Some(&result)), Probe::NotEnforced);
        for (status, replies) in [
            (200, Some(&error[..])),
            (200, Some(&[][..])),
            (200, None),
            (400, Some(&[][..])),
            (404, Some(&[][..])),
            (406, Some(&[][..])),
            (500, Some(&[][..])),
        ] {
            let verdict = probe_verdict(status, replies);
            assert!(
                matches!(verdict, Probe::Inconclusive(_)),
                "{status}: {verdict:?}"
            );
            assert_eq!(verdict.refusal().as_deref(), Some(TOKEN_PROBE_INCONCLUSIVE));
        }
        assert_eq!(
            Probe::NotEnforced.refusal().as_deref(),
            Some(TOKEN_NOT_ENFORCED)
        );
    }

    #[test]
    fn chunked_bodies_and_sse_events_are_decoded() {
        let raw = b"5\r\nhello\r\n7;ext=1\r\n, world\r\n0\r\nTrailer: x\r\n\r\n";
        let mut body = String::new();
        Chunked {
            inner: &raw[..],
            left: 0,
            done: false,
        }
        .read_to_string(&mut body)
        .unwrap();
        assert_eq!(body, "hello, world");

        let sse = b": comment\nevent: message\ndata: {\"a\":1}\n\ndata: {\"b\":\ndata: 2}\n\n";
        let mut seen = Vec::new();
        sse_messages(&mut &sse[..], |message| seen.push(message)).unwrap();
        assert_eq!(seen, vec![json!({"a": 1}), json!({"b": 2})]);
    }

    #[test]
    fn oversized_lines_and_bodies_are_errors_not_allocations() {
        let long = format!("data: {}\n\n", "x".repeat(MAX_LINE + 10));
        let error = sse_messages(&mut long.as_bytes(), |_| {}).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        let chunk = format!("{}\r\n", "f".repeat(MAX_LINE + 10));
        let mut chunked = Chunked {
            inner: chunk.as_bytes(),
            left: 0,
            done: false,
        };
        assert!(chunked.read(&mut [0u8; 16]).is_err());
        let body = vec![b'x'; MAX_MESSAGE_BYTES + 1];
        assert!(read_body(&mut &body[..]).is_err());
    }
}
