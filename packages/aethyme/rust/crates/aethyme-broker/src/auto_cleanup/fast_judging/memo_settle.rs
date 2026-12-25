//! How long a change must settle before a verdict is remembered.

use super::*;

/// How long before the judgment started a fingerprinted path must have been
/// last modified for a keep to be remembered: a path that changed while it
/// was judged may already differ from what the judgment saw.
const MEMO_SETTLE_MS: i64 = 2_000;

#[cfg(test)]
std::thread_local! {
    /// Test seam: the settle time in ms, so a fixture written a moment ago
    /// can be remembered.
    pub(crate) static MEMO_SETTLE_OVERRIDE_MS: std::cell::Cell<Option<i64>> =
        const { std::cell::Cell::new(None) };
}

pub(super) fn memo_settle_ms() -> i64 {
    #[cfg(test)]
    if let Some(settle) = MEMO_SETTLE_OVERRIDE_MS.with(std::cell::Cell::get) {
        return settle;
    }
    MEMO_SETTLE_MS
}
