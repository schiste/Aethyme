//! Debug-build crash point used by recovery tests.

use super::*;

#[cfg(debug_assertions)]
pub(super) fn crash_after_applied_file_for_test(applied: usize) {
    let requested = std::env::var("AETHYME_TEST_GRAPH_REFRESH_CRASH_AFTER_FILES")
        .ok()
        .and_then(|value| value.parse::<usize>().ok());
    if requested == Some(applied) {
        panic!("test-injected graph refresh interruption after {applied} file(s)");
    }
}

#[cfg(not(debug_assertions))]
pub(super) fn crash_after_applied_file_for_test(_applied: usize) {}
