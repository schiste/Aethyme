//! Counting the Git children that timed out on this thread.

use super::*;

#[cfg(test)]
pub(crate) fn test_remote_queries() -> usize {
    TEST_REMOTE_QUERIES.with(std::cell::Cell::get)
}

/// A snapshot for callers that must detect Git timeouts hidden by a
/// best-effort `Option`-returning read helper.
pub(crate) fn git_timeout_generation() -> u64 {
    GIT_TIMEOUT_GENERATION.with(std::cell::Cell::get)
}

pub(in super::super) fn note_git_timeout() {
    GIT_TIMEOUT_GENERATION.with(|generation| {
        generation.set(generation.get().wrapping_add(1));
    });
}
