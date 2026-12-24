//! How much this invocation has written.

use super::*;

pub(crate) fn snapshot() -> OutputSnapshot {
    INVOCATION_OUTPUT.with(Cell::get)
}

/// Bytes printed through [`out!`] by every thread of this process so far.
/// Another thread (the interrupted-command flush) can read it, unlike the
/// per-invocation snapshot.
pub(crate) fn process_emitted_bytes() -> u64 {
    EMITTED.load(Ordering::Relaxed)
}

pub(crate) fn emitted_since(snapshot: OutputSnapshot) -> bool {
    emitted_bytes_since(snapshot) > 0
}

pub(crate) fn emitted_bytes_since(snapshot: OutputSnapshot) -> u64 {
    INVOCATION_OUTPUT.with(|state| {
        state
            .get()
            .emitted_bytes
            .saturating_sub(snapshot.emitted_bytes)
    })
}
