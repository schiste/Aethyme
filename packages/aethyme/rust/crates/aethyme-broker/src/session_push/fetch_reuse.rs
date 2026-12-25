//! When an earlier default-branch fetch may stand in for a new one.

use super::*;

/// How recent a default-branch fetch `push` reuses instead of fetching again.
pub(super) const PUSH_FETCH_REUSE_WINDOW_MS: i64 = 60_000;

/// Set to `off` to make every `push` fetch the default branch itself.
pub(crate) const PUSH_FETCH_REUSE_ENV: &str = "AETHYME_PUSH_FETCH_REUSE";

/// Whether `push` may reuse a recent default-branch fetch; read once.
pub(super) fn push_fetch_reuse_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| {
        !matches!(
            std::env::var(PUSH_FETCH_REUSE_ENV),
            Ok(value) if value.trim().eq_ignore_ascii_case("off")
        )
    })
}

/// How old the recorded default-branch fetch is, when `push` may reuse it.
///
/// `None` without a record, after a failed fetch, for a record in the future
/// (a clock that stepped back proves nothing about freshness), and for one
/// older than `window_ms`.
pub(super) fn reusable_fetch_age_ms(
    recorded: Option<&str>,
    now_ms: i64,
    window_ms: i64,
) -> Option<i64> {
    let started_at_ms = recorded?.trim().parse::<i64>().ok()?;
    let age_ms = now_ms.checked_sub(started_at_ms)?;
    (0..=window_ms).contains(&age_ms).then_some(age_ms)
}

/// Whole seconds between `listed_at_ms` and `now_ms`; zero for a clock that
/// stepped back.
pub(super) fn listing_age_seconds(listed_at_ms: i64, now_ms: i64) -> u64 {
    u64::try_from(now_ms.saturating_sub(listed_at_ms) / 1000).unwrap_or(0)
}

/// Set to `off` to make every `push` fetch the default branch even when its
/// own remote read showed the default branch had not moved.
pub(crate) const PUSH_FETCH_SKIP_UNMOVED_ENV: &str = "AETHYME_PUSH_FETCH_SKIP_UNMOVED";

/// Whether `push` may skip the default-branch fetch on proof that the remote
/// default branch is where the tracking ref already is; read once.
pub(crate) fn push_fetch_skip_unmoved_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| {
        !matches!(
            std::env::var(PUSH_FETCH_SKIP_UNMOVED_ENV),
            Ok(value) if value.trim().eq_ignore_ascii_case("off")
        )
    })
}
