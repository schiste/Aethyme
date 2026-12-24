//! Catching the termination signals, and dying of them.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::Instant;

mod handlers;
mod raising;
mod signal_handler;
mod watcher;

pub(super) use handlers::Handlers;
pub(super) use raising::await_raise;
use raising::interrupted;
use signal_handler::on_signal;
use watcher::ensure_watcher;

const SIGNALS: [libc::c_int; 3] = [libc::SIGINT, libc::SIGTERM, libc::SIGHUP];

/// The pipe's write end, for the handler; `-1` until the watcher runs.
static PIPE_WRITE: AtomicI32 = AtomicI32::new(-1);

/// The first signal caught, `0` before any.
static CAUGHT: AtomicI32 = AtomicI32::new(0);

/// Whether a termination signal was caught.
pub(super) fn caught() -> bool {
    CAUGHT.load(Ordering::SeqCst) != 0
}

static WATCHER: OnceLock<bool> = OnceLock::new();
