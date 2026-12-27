//! Expiring the refs that pin retired commits.

use super::*;

impl Broker {
    /// Expire `refs/aethyme/retired/<session>/<commit>` pins: a pin goes once
    /// its commit is contained in a delivery target (the default branch or
    /// its remote-tracking ref) or another remote-tracking ref, which a
    /// session branch or scratch ref deleted later cannot undo; or once its
    /// session has been cleaned for 30 days. Never otherwise. At most `RETIRED_PIN_CHECKS_PER_RUN` pins
    /// are checked per run, from a cursor. Returns the pins left.
    #[cfg(test)]
    pub(crate) fn prune_retired_pins(&self) -> Result<usize, String> {
        self.prune_retired_pins_until(None)
    }

    /// [`Self::prune_retired_pins`], stopping at `deadline` (the cursor
    /// keeps the place). Cheapest evidence first: the session's age (a
    /// database read), then ancestry of the default branch's tip (one
    /// `merge-base`), and only then the scan of every remote-tracking ref,
    /// which on the busiest repository (4,466 remote refs) made this step
    /// 140 to 457 s of each retirement run.
    pub(crate) fn prune_retired_pins_until(
        &self,
        deadline: Option<Instant>,
    ) -> Result<usize, String> {
        let root = self.main_root().to_path_buf();
        let listing = run_git_text(
            &root,
            &[
                "for-each-ref",
                "--format=%(refname) %(objectname)",
                "refs/aethyme/retired/",
            ],
        )?;
        let pins = listing
            .lines()
            .filter_map(|line| line.split_once(' '))
            .map(|(refname, commit)| (refname.to_string(), commit.to_string()))
            .collect::<Vec<_>>();
        if pins.is_empty() {
            return Ok(0);
        }
        let mut targets = vec!["refs/remotes/".to_string()];
        let upstream = self.repo_handle().upstream_default();
        if let Some((upstream_ref, _)) = upstream.as_ref()
            && let Some((_, branch)) = upstream_ref
                .trim_start_matches("refs/remotes/")
                .split_once('/')
        {
            targets.push(format!("refs/heads/{branch}"));
        }
        // Thirty days, the same rule as the ref-backlog lane's `aethyme_refs`
        // (not `recovery_archive_days`, which keeps archives for 90).
        let days = super::super::aethyme_refs::EXPIRY_DAYS;
        let now = crate::clock::epoch_ms();
        let cursor = self
            .store_ref()
            .meta_get(CHECKOUT_RETIREMENT_PIN_CURSOR_KEY)
            .ok()
            .flatten()
            .unwrap_or_default();
        let start = pins
            .iter()
            .position(|(refname, _)| refname.as_str() > cursor.as_str())
            .unwrap_or(0);
        let mut removed = 0;
        let mut last = cursor.clone();
        for (refname, commit) in pins
            .iter()
            .cycle()
            .skip(start)
            .take(RETIRED_PIN_CHECKS_PER_RUN.min(pins.len()))
        {
            if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                crate::phase_telemetry::add(
                    "checkout_retirement_pins_stopped_deadline",
                    std::time::Duration::ZERO,
                );
                break;
            }
            last.clone_from(refname);
            let session_cleaned_long_ago = days > 0
                && refname
                    .strip_prefix("refs/aethyme/retired/")
                    .and_then(|rest| rest.split('/').next())
                    .and_then(|id| id.parse::<i64>().ok())
                    .and_then(|id| self.store_ref().session(id).ok())
                    .is_some_and(|session| {
                        session.cleanup_state == crate::SessionCleanupState::Cleaned
                            && session.cleanup_completed_at.is_some_and(|cleaned| {
                                now.saturating_sub(cleaned) > i64::from(days) * 86_400_000
                            })
                    });
            let contained = session_cleaned_long_ago
                || upstream.as_ref().is_some_and(|(_, upstream_tip)| {
                    matches!(
                        self.repo_handle()
                            .is_ancestor_checked(commit.as_str(), upstream_tip.as_str()),
                        Ok(true)
                    )
                })
                || {
                    crate::phase_telemetry::add(
                        "checkout_retirement_pins_remote_scan",
                        std::time::Duration::ZERO,
                    );
                    let mut args = vec![
                        "for-each-ref",
                        "--count=1",
                        "--contains",
                        commit.as_str(),
                        "--format=%(refname)",
                    ];
                    args.extend(targets.iter().map(String::as_str));
                    !run_git_text(&root, &args)?.trim().is_empty()
                };
            if contained || session_cleaned_long_ago {
                run_git_text(&root, &["update-ref", "-d", refname, commit])?;
                removed += 1;
                crate::phase_telemetry::add(
                    "checkout_retirement_pins_expired",
                    std::time::Duration::ZERO,
                );
            }
        }
        crate::warn_unrecorded(
            "advance the retired-pin cursor",
            self.store_ref()
                .meta_set(CHECKOUT_RETIREMENT_PIN_CURSOR_KEY, &last),
        );
        Ok(pins.len() - removed)
    }
}
