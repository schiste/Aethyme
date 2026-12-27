//! Starting the fake server, from the environment or in this process.

use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, TcpListener};
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex};
use std::thread;

use super::request::handle;
use super::{
    BIND_ENV, FAKE_SERVER_ENV, FakeOptions, Sessions, TOKEN_ENV, TOKEN_FILE_FLAG_ENV,
    UNAUTHENTICATED_STATUS_ENV,
};

/// Serve forever on the port in `AETHYME_MCP_PORT` when [`FAKE_SERVER_ENV`]
/// is set; otherwise return at once (the test then passes trivially).
pub fn run_from_env() {
    if std::env::var_os(FAKE_SERVER_ENV).is_none() {
        return;
    }
    let port: u16 = std::env::var("AETHYME_MCP_PORT")
        .ok()
        .and_then(|port| port.parse().ok())
        .expect("AETHYME_MCP_PORT");
    let options = FakeOptions {
        bind: std::env::var(BIND_ENV)
            .ok()
            .and_then(|bind| bind.parse().ok())
            .unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST)),
        token: token_from_file()
            .or_else(|| std::env::var(TOKEN_ENV).ok())
            .filter(|token| !token.is_empty()),
        unauthenticated_status: std::env::var(UNAUTHENTICATED_STATUS_ENV)
            .unwrap_or_else(|_| "401 Unauthorized".into()),
    };
    let listener = TcpListener::bind((options.bind, port)).expect("bind the fake server");
    serve(listener, options);
}

fn token_from_file() -> Option<String> {
    let flag = std::env::var(TOKEN_FILE_FLAG_ENV).ok()?;
    let args: Vec<String> = std::env::args().collect();
    let path = args
        .iter()
        .position(|arg| *arg == flag)
        .and_then(|index| args.get(index + 1))?;
    std::fs::read_to_string(path).ok()
}

/// Start the fake server in this process on a free port; its port.
pub fn spawn_in_process(options: FakeOptions) -> u16 {
    let listener = TcpListener::bind((options.bind, 0)).expect("bind the fake server");
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || serve(listener, options));
    port
}

fn serve(listener: TcpListener, options: FakeOptions) {
    let sessions = Arc::new(Sessions {
        known: Mutex::new(HashSet::new()),
        next: AtomicU64::new(1),
    });
    let options = Arc::new(options);
    for stream in listener.incoming().flatten() {
        let sessions = Arc::clone(&sessions);
        let options = Arc::clone(&options);
        thread::spawn(move || {
            let _ignored = handle(stream, &sessions, &options);
        });
    }
}
