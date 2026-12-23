//! Open-file headroom of the long-running MCP processes (the hub and the
//! front door). macOS starts login items with a soft limit of 256, which a
//! few dozen agents can fill without any leak.

use std::time::Duration;

use serde_json::{Value, json};

/// Enough for every client, upstream and session the hub and the front door
/// accept at once, and below macOS's per-process ceiling.
const WANTED: libc::rlim_t = 8192;

/// How long an accept loop rests after a failed accept: the pending
/// connection keeps the listener readable, so retrying at once would spin.
pub(super) const ACCEPT_RETRY: Duration = Duration::from_millis(100);

/// The refusal a client is told when no descriptor is left to serve it.
pub(super) const EXHAUSTED: &str = "out_of_open_files";

fn limits() -> Option<libc::rlimit> {
    let mut limits = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: `limits` is a valid rlimit to write to.
    (unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &raw mut limits) } == 0).then_some(limits)
}

/// Raise this process's soft limit towards [`WANTED`]; never lowers it and
/// never passes the hard limit. A failure leaves the limit as it was.
pub(super) fn raise_limit() {
    let Some(mut limits) = limits() else { return };
    let wanted = WANTED.min(limits.rlim_max);
    if limits.rlim_cur >= wanted {
        return;
    }
    limits.rlim_cur = wanted;
    // SAFETY: `limits` is a valid rlimit; only this process is changed.
    if unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &raw const limits) } != 0 {
        eprintln!(
            "aethyme mcp: could not raise the open-file limit: {}",
            std::io::Error::last_os_error()
        );
    }
}

/// What `status` reports: descriptors open now, and the soft limit.
pub(super) fn usage() -> Value {
    let open = std::fs::read_dir("/dev/fd").map(Iterator::count).ok();
    json!({"open": open, "limit": limits().map(|limits| limits.rlim_cur)})
}
