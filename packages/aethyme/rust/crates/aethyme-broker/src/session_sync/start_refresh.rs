//! Refreshing the default branch before `start`.

use super::*;

pub(super) fn start_refresh_budget(
    configured_git_timeout: std::time::Duration,
) -> std::time::Duration {
    configured_git_timeout.min(START_REFRESH_MAX_BUDGET)
}

impl StartRefresh {
    pub(crate) fn require_fresh_implicit_base(
        &self,
        explicit_base: Option<&str>,
    ) -> Result<(), BrokerOpError> {
        if explicit_base.is_none() && self.fetched == Some(false) {
            return Err(BrokerOpError::StartBaseUnavailable {
                reason: format!(
                    "the remote default branch was not freshly confirmed: {}. No worktree was created. Retry after fetch succeeds, or use --base <commit> for intentional pinned work; cached ref age is not proof of remote freshness",
                    self.error.as_deref().unwrap_or("fetch failed")
                ),
            });
        }
        Ok(())
    }

    /// Copy the refresh outcome onto the chosen base.
    pub(crate) fn record(self, base: &mut SessionStartBase) {
        base.fetched = self.fetched;
        base.fetch_error = self.error;
        base.cached_ref_age_seconds = self.cached_ref_age_seconds;
    }
}

impl crate::Broker {
    /// Fetch exactly the default branch before `start` chooses a base, so a
    /// new worktree starts from the remote's tip rather than the last fetch.
    ///
    /// This runs before the session exists, so it cannot go through the
    /// coordinated operation lane: every coordinated operation is recorded
    /// against a session row, and a session's provenance anchor
    /// (`adopted_head`) is immutable once registered, so the base cannot be
    /// moved after the fact. It is a bounded read of one remote-tracking ref,
    /// which Git's own ref locking keeps safe against a concurrent fetch.
    /// `push`, `sync` and `start --reuse/--adopt` have a session and use the
    /// coordinated lane. Implicit creation requires this fetch to succeed;
    /// explicit pinned bases retain the refresh diagnostic without failing.
    pub(crate) fn refresh_default_branch_before_start(&self) -> StartRefresh {
        let repo = self.repo_handle();
        let Some(default) = tracked_default(repo) else {
            if !matches!(repo.has_configured_remote_default(), Ok(false)) {
                return StartRefresh {
                    fetched: Some(false),
                    error: Some(
                        "the configured remote default ref is unavailable or its configuration could not be verified; fetch the default branch and repair its tracking configuration before retrying".into(),
                    ),
                    cached_ref_age_seconds: None,
                };
            }
            return StartRefresh {
                fetched: None,
                error: None,
                cached_ref_age_seconds: None,
            };
        };
        match repo.fetch_branch_into_tracking_ref(
            &default.remote,
            &default.branch,
            start_refresh_budget(crate::git::git_timeout()),
        ) {
            Ok(()) => StartRefresh {
                fetched: Some(true),
                error: None,
                cached_ref_age_seconds: None,
            },
            Err(error) => StartRefresh {
                fetched: Some(false),
                error: Some(format!(
                    "fetching {} failed ({})",
                    default.tracking_ref,
                    crate::fetch_failure::record_and_summarize(&error)
                )),
                cached_ref_age_seconds: repo.ref_age_seconds(&default.tracking_ref),
            },
        }
    }
}
