//! What `status` and `broker start` say about transcripts.

use super::*;

/// The transcript rows of `broker status` (every form): linkage that stayed
/// degraded, and the default-on notice while the first-run wait runs.
pub(crate) fn status_advice() -> Vec<crate::StatusAdvice> {
    run::linkage_degraded_advice()
        .into_iter()
        .chain(first_run::default_on_advice())
        .collect()
}

/// The default-on notice for `broker start`, starting the first-run wait
/// when it is shown for the first time (a no-op in tests).
pub(crate) fn start_notice_lines() -> Vec<String> {
    first_run::default_on_advice()
        .map(|advice| first_run::start_lines(&advice))
        .unwrap_or_default()
}
