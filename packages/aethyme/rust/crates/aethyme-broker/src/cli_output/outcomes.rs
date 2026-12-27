//! Whether writes failed.

use super::*;

pub(crate) fn failed_since(snapshot: OutputSnapshot) -> bool {
    INVOCATION_OUTPUT.with(|state| state.get().write_failures > snapshot.write_failures)
}

pub(crate) fn output_attempted_since(snapshot: OutputSnapshot) -> bool {
    emitted_since(snapshot) || failed_since(snapshot)
}

pub(super) fn record_success(bytes: u64) {
    EMITTED.fetch_add(bytes, Ordering::Relaxed);
    INVOCATION_OUTPUT.with(|state| {
        let current = state.get();
        state.set(OutputSnapshot {
            emitted_bytes: current.emitted_bytes.saturating_add(bytes),
            write_failures: current.write_failures,
        });
    });
}

pub(super) fn record_failure() {
    INVOCATION_OUTPUT.with(|state| {
        let current = state.get();
        state.set(OutputSnapshot {
            emitted_bytes: current.emitted_bytes,
            write_failures: current.write_failures.saturating_add(1),
        });
    });
}
