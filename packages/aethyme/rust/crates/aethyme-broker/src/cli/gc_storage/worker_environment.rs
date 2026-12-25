//! What tells a worker it runs under a test or a build.

use super::*;

pub(super) const ARTIFACT_WORKER_TEST_ENVIRONMENT_KEYS: &[&str] = &[
    crate::BROKER_DB_ENV,
    "AETHYME_TEST_DB_SUFFIX",
    crate::disk_headroom::TEST_AVAILABLE_BYTES_ENV,
    crate::disk_headroom::TEST_AVAILABLE_INODES_ENV,
    "CARGO_MANIFEST_DIR",
    "CARGO_TARGET_DIR",
    "CARGO_BIN_EXE_aethyme",
];

pub(super) fn artifact_worker_test_or_build_environment() -> bool {
    cfg!(test) || artifact_worker_environment_has(|key| std::env::var_os(key).is_some())
}

pub(super) fn artifact_worker_environment_has(mut present: impl FnMut(&str) -> bool) -> bool {
    ARTIFACT_WORKER_TEST_ENVIRONMENT_KEYS
        .iter()
        .any(|key| present(key))
}
