//! Whether this process may start a background worker.

use super::*;

/// Whether this process must not start detached background work: a test
/// binary, a private worker, or a command pinned to a test database.
pub(crate) fn background_process_is_suppressed() -> bool {
    artifact_worker_process_is_suppressed()
}

pub(in super::super) fn artifact_worker_process_is_suppressed() -> bool {
    cfg!(test)
        || std::env::var_os(ARTIFACT_SWEEP_WORKER_ENV).is_some()
        || [
            crate::BROKER_DB_ENV,
            "AETHYME_TEST_DB_SUFFIX",
            crate::disk_headroom::TEST_AVAILABLE_BYTES_ENV,
            crate::disk_headroom::TEST_AVAILABLE_INODES_ENV,
            TEST_ARTIFACT_SWEEP_DISCOVERY_ENTRIES_ENV,
            "CARGO_MANIFEST_DIR",
            "CARGO_TARGET_DIR",
            "CARGO_BIN_EXE_aethyme",
        ]
        .iter()
        .any(|key| std::env::var_os(key).is_some())
}
