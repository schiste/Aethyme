//! Unsupported capture and drain errors.

use super::*;

#[cfg(not(unix))]
pub(super) fn unsupported_pipe_capture() -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        "bounded nonblocking gate pipe capture is unavailable on this platform",
    )
}

pub(super) fn record_drain_error(
    failed: &AtomicBool,
    slot: &Mutex<Option<String>>,
    error: &io::Error,
) {
    if let Ok(mut message) = slot.lock()
        && message.is_none()
    {
        *message = Some(error.to_string());
    }
    failed.store(true, Ordering::Release);
}
