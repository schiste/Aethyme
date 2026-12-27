//! The general time bound on one Git child.

use super::*;

/// Overrides [`DEFAULT_GIT_TIMEOUT`], in whole seconds.
pub(crate) const GIT_TIMEOUT_ENV: &str = "AETHYME_GIT_TIMEOUT_SECS";

/// How long one broker git invocation may run before it is killed. Generous
/// on purpose: it exists to turn a hang into an error, not to police a slow
/// but progressing fetch.
const DEFAULT_GIT_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// The deadline for one git invocation, from the value of
/// [`GIT_TIMEOUT_ENV`]. A missing, unparsable or zero value keeps the
/// default: a zero budget would fail every call, which nobody means.
pub(in super::super) fn git_timeout_from(value: Option<&str>) -> Duration {
    value
        .and_then(|value| value.trim().parse::<u64>().ok())
        .filter(|seconds| *seconds > 0)
        .map(Duration::from_secs)
        .unwrap_or(DEFAULT_GIT_TIMEOUT)
}

/// The per-call Git limit when `AETHYME_GIT_TIMEOUT_SECS` does not shorten it.
pub(crate) fn default_git_timeout() -> Duration {
    DEFAULT_GIT_TIMEOUT
}

pub(crate) fn git_timeout() -> Duration {
    let configured = git_timeout_from(std::env::var(GIT_TIMEOUT_ENV).ok().as_deref());
    GIT_DEADLINE.with(|deadline| match deadline.get() {
        Some(deadline) => deadline
            .saturating_duration_since(Instant::now())
            .min(configured)
            .max(Duration::from_millis(1)),
        None => configured,
    })
}
