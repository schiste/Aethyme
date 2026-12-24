//! The built-in wake-on-request proxy (#1214).
//!
//! The supervisor listens on loopback (`127.0.0.1:4180` by default,
//! `AETHYME_ENV_PROXY_PORT` overrides). A request is routed by its `Host`
//! header through the route table:
//!
//! - an **active** environment's component is forwarded to its reserved port;
//!   after the request head, bytes are copied both ways until either side
//!   closes, which also carries WebSocket upgrades;
//! - a **parked** environment is woken first and the request is **held** for
//!   at most its health timeouts, then answered with `503` naming the
//!   environment and `aethyme env logs` if the wake did not succeed;
//! - a **static** component's files are served directly, with no process.
//!
//! Routing is per connection: the first request's `Host` decides where the
//! whole connection goes. A route with `paths` (#1296) sends a request whose
//! path is under one of them (longest prefix wins, the prefix is kept) to
//! that path's target instead: another route of the table, held and woken
//! like a host route, or an external `http://` URL, whose `Host` header the
//! proxy rewrites. Upgrades are spliced the same way, so `/ws` works.
//!
//! Control endpoints (for external proxies and scripts):
//!
//! - `GET /__aethyme/routes`: the route table as JSON, with an `ETag`
//!   (`If-None-Match` answers `304`);
//! - `POST /__aethyme/wake/<namespace>`: wake and answer once healthy (`200`)
//!   or failed (`503` with `Retry-After`). It runs repository commands, so it
//!   requires `Authorization: Bearer <token>`, the token in
//!   `<host state>/environments/proxy.token` (owner-only). It only acts on an
//!   existing environment: an unknown namespace is `404`, never a creation.
//!   Commands run are always the environment's recorded snapshot.

use super::routes::Route;
use std::io::{self};
#[cfg(test)]
use std::io::{Read, Write};
#[cfg(test)]
use std::net::TcpListener;
use std::net::TcpStream;
use std::path::PathBuf;
use std::time::Duration;

mod control;
mod forwarding;
mod handling;
mod request;
mod response;
mod server;
mod static_serving;
mod targeting;
mod token;
mod upstream;
mod waking;

use control::control_request;
use forwarding::forward_url;
use handling::handle;
use request::read_head;
use response::{path_target_unavailable, respond, respond_json, route_snapshot_unavailable};
pub use server::serve;
use static_serving::{content_type, serve_static};
use targeting::{ensure_awake, target};
pub use token::{ensure_token, proxy_port};
use upstream::{open_upstream, splice};
use waking::{settle, touch_debounced, wake_lock};

pub const PROXY_PORT_ENV: &str = "AETHYME_ENV_PROXY_PORT";

pub const DEFAULT_PROXY_PORT: u16 = 4180;

pub const TOKEN_FILE: &str = "proxy.token";

const HEAD_LIMIT: usize = 64 * 1024;

const STATIC_LIMIT: u64 = 64 * 1024 * 1024;

const CONTROL_PREFIX: &str = "/__aethyme/";

/// Activity from proxied requests is recorded at most this often per
/// environment.
const TOUCH_DEBOUNCE: Duration = Duration::from_secs(1);

pub struct ProxyConfig {
    pub root: PathBuf,
    pub store_path: PathBuf,
    pub host_db: PathBuf,
    pub token: String,
    /// Recorded as the lease holder when the proxy wakes an environment.
    pub holder_pid: Option<u32>,
}

struct Head {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    /// Everything read so far: the head and any body bytes after it.
    raw: Vec<u8>,
}

/// Where one request goes once its host's route is known.
enum Target {
    Route(Route),
    Url(String),
}

/// Tries for one request. A redeploy can cost two: one to a server it is
/// stopping, and one to a route read before the swap began.
const UPSTREAM_ATTEMPTS: usize = 3;

/// How long a replayable request waits to see the upstream answer before it is
/// committed to that upstream. A slower response streams normally, but cannot be
/// replayed if the upstream stops before it starts.
const FIRST_BYTE_WINDOW: Duration = Duration::from_secs(5);

enum Upstream {
    /// Connected, and the request is sent.
    Ready(TcpStream),
    /// Gone with no response, and the request is safe to send again.
    Lost(io::Error),
}

#[cfg(test)]
mod upstream_tests {
    use super::*;

    fn head(method: &str, headers: &[(&str, &str)]) -> Head {
        Head {
            method: method.into(),
            path: "/".into(),
            headers: headers
                .iter()
                .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
                .collect(),
            raw: format!("{method} / HTTP/1.1\r\n\r\n").into_bytes(),
        }
    }

    /// A server that reads the request, then does what `then` says.
    fn server(then: fn(TcpStream)) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0u8; 256];
            assert!(stream.read(&mut request).unwrap() > 0);
            then(stream);
        });
        port
    }

    #[test]
    fn a_server_that_stops_before_answering_can_be_asked_again() {
        let port = server(drop);
        assert!(matches!(
            open_upstream(port, &head("GET", &[])).unwrap(),
            Upstream::Lost(_)
        ));
    }

    #[test]
    fn a_server_that_answers_is_kept_with_its_response_unread() {
        let port = server(|mut stream| stream.write_all(b"HTTP/1.1 200 OK\r\n\r\n").unwrap());
        let Upstream::Ready(mut upstream) = open_upstream(port, &head("GET", &[])).unwrap() else {
            panic!("the server answered");
        };
        let mut response = String::new();
        upstream.read_to_string(&mut response).unwrap();
        assert_eq!(response, "HTTP/1.1 200 OK\r\n\r\n");
    }

    /// The server may have acted on these before it stopped, so they are never
    /// sent twice, and the proxy must not wait for an answer before streaming a
    /// body the server may be waiting for.
    #[test]
    fn a_request_that_can_change_state_is_never_held_for_a_replay() {
        for request in [
            head("POST", &[]),
            head("DELETE", &[]),
            head("GET", &[("content-length", "3")]),
            head("GET", &[("Transfer-Encoding", "chunked")]),
        ] {
            let port = server(drop);
            assert!(matches!(
                open_upstream(port, &request).unwrap(),
                Upstream::Ready(_)
            ));
        }
    }

    #[test]
    fn a_refused_connection_sent_nothing_so_any_request_may_try_again() {
        let port = {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.local_addr().unwrap().port()
        };
        assert!(matches!(
            open_upstream(port, &head("POST", &[])).unwrap(),
            Upstream::Lost(_)
        ));
    }
}
