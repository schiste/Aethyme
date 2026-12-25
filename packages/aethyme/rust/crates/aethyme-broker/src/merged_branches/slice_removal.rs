//! One slice of the lane, which deletes branches.

use super::*;

impl crate::Broker {
    pub(super) fn merged_branch_slice(
        &self,
        summary: &mut MergedBranchSummary,
        after_listing: &mut dyn FnMut(),
    ) -> Result<(), &'static str> {
        let repo = self.repo_handle();
        let Some(default) = crate::session_push::tracked_default(repo) else {
            return Err("no_fetched_default_branch");
        };
        let default_branch = default.branch.clone();
        let listing = {
            let _span = crate::phase_telemetry::span("merged_branches_list_branches");
            repo.for_each_local_branch()
                .map_err(|_| "branch_listing_failed")?
        };
        let checked_out = {
            let _span = crate::phase_telemetry::span("merged_branches_list_checkouts");
            repo.worktree_inventory()
                .map_err(|_| "worktree_listing_failed")?
                .into_iter()
                .filter_map(|entry| entry.branch)
                .filter_map(|branch| branch.strip_prefix("refs/heads/").map(str::to_string))
                .collect::<BTreeSet<_>>()
        };
        let mut sessions_by_branch = {
            let _span = crate::phase_telemetry::span("merged_branches_list_sessions");
            let names = listing
                .iter()
                .map(|(name, _)| name.as_str())
                .filter(|name| *name != default_branch)
                .collect();
            self.store_ref()
                .sessions_on_branches(&names)
                .map_err(|_| "session_lookup_failed")?
        };

        // Local branches every one of whose sessions is cleaned, by name.
        // One with a session not cleaned is kept, and counted, without taking
        // a place in the window: on the busiest repository those were 170 of
        // the 200 a slice judged.
        let mut candidates = Vec::new();
        for (name, tip) in &listing {
            if *name == default_branch {
                continue;
            }
            let Some(sessions) = sessions_by_branch.remove(name) else {
                continue;
            };
            if sessions
                .iter()
                .any(|session| session.cleanup_state != crate::SessionCleanupState::Cleaned)
            {
                record_keep(summary, "session_not_cleaned");
                continue;
            }
            candidates.push((name.clone(), tip.clone(), sessions));
        }
        summary.cleaned_session_branches = candidates.len() as u64;
        if candidates.is_empty() {
            attach_summary(summary);
            return Ok(());
        }
        after_listing();
        let cursor = self.store_ref().meta_get(CURSOR_KEY).ok().flatten();
        let start = cursor
            .as_deref()
            .and_then(|cursor| {
                candidates
                    .iter()
                    .position(|(name, _, _)| name.as_str() > cursor)
            })
            .unwrap_or(0);
        let window: Vec<_> = candidates
            .iter()
            .cycle()
            .skip(start)
            .take(CHECKS_PER_RUN.min(candidates.len()))
            .collect();
        // Judge from facts read without the lifecycle claim: the ancestry of
        // two fixed commits (Git), the recovery archives (one listing of
        // their directories for the slice), the sessions and checkouts
        // listed above. Holding the claim for that kept a foreground
        // `finish` or `start` waiting for the whole slice budget (7 to 26 s
        // per run on the busiest repository). A branch judged for deletion is
        // judged again under the claim, just before the delete, which itself
        // refuses a tip that moved; nothing judged kept is touched.
        let archives = SliceArchives::default();
        let mut judged = 0usize;
        let mut to_delete = Vec::new();
        {
            let _span = crate::phase_telemetry::span("merged_branches_judge");
            let started = Instant::now();
            for (index, (name, tip, sessions)) in window.iter().enumerate() {
                if started.elapsed() >= slice_budget() {
                    crate::phase_telemetry::add("merged_branches_slice_budget", Duration::ZERO);
                    break;
                }
                judged = index + 1;
                let checked_out = checked_out.contains(name);
                // A fact is read only when no earlier one keeps the branch.
                let recovery_archive = !checked_out && {
                    let _span = crate::phase_telemetry::span("merged_branches_restorable_state");
                    sessions.iter().any(|session| {
                        self.has_restorable_state_with(session, |owner| archives.holds(self, owner))
                            != Some(false)
                    })
                };
                let merged = (!checked_out && !recovery_archive)
                    .then(|| {
                        let _span = crate::phase_telemetry::span("merged_branches_ancestry");
                        repo.is_ancestor_checked(tip, &default.commit).ok()
                    })
                    .flatten();
                let facts = BranchFacts {
                    session_not_cleaned: false,
                    checked_out,
                    recovery_archive,
                    merged,
                };
                match judge(facts) {
                    Verdict::Delete => to_delete.push(index),
                    Verdict::Keep(reason) => record_keep(summary, reason),
                }
            }
        }
        // The lane's last processed branch: everything up to it was judged
        // and, when judged for deletion, deleted or kept under the claim.
        let mut processed = judged;
        let mut deleted = 0usize;
        if !to_delete.is_empty() {
            #[cfg(test)]
            AFTER_JUDGING.with(|hook| {
                if let Some(hook) = hook.borrow_mut().as_mut() {
                    hook();
                }
            });
            let Some(_lock) = crate::file_lock::try_acquire_repository_lifecycle_lock(
                self.main_root(),
                LIFECYCLE_LANE,
            )
            .ok()
            .flatten() else {
                return Err("yielded_to_foreground");
            };
            let _span = crate::phase_telemetry::span("merged_branches_claimed");
            let claimed = Instant::now();
            for index in to_delete {
                if deleted >= DELETES_PER_RUN || claimed.elapsed() >= CLAIM_HOLD_BUDGET {
                    crate::phase_telemetry::add(
                        if deleted >= DELETES_PER_RUN {
                            "merged_branches_slice_budget"
                        } else {
                            "merged_branches_claim_budget"
                        },
                        Duration::ZERO,
                    );
                    // Resume from this branch next run.
                    processed = index;
                    break;
                }
                let (name, tip, _) = window[index];
                // The facts above were read before the lifecycle claim; a
                // checkout started or reopened meanwhile could use the
                // branch. Under the claim, judge it again just before the
                // delete, which itself refuses a tip that moved.
                let verdict = match self.keep_reason_now(name) {
                    Some(reason) => Verdict::Keep(reason),
                    None => match repo.delete_branch_ref_checked(name, tip) {
                        Ok(()) => Verdict::Delete,
                        Err(_) => Verdict::Keep("delete_failed"),
                    },
                };
                match verdict {
                    Verdict::Delete => {
                        deleted += 1;
                        crate::phase_telemetry::add("merged_branches_deleted", Duration::ZERO);
                    }
                    Verdict::Keep(reason) => record_keep(summary, reason),
                }
            }
        }
        let last = match processed.checked_sub(1) {
            Some(index) => window[index].0.clone(),
            None => cursor.clone().unwrap_or_default(),
        };
        summary.deleted = deleted as u64;
        summary.deleted_total = summary.deleted_total.saturating_add(deleted as u64);
        crate::warn_unrecorded(
            "advance the merged-branch cursor",
            self.store_ref().meta_set(CURSOR_KEY, &last),
        );
        attach_summary(summary);
        Ok(())
    }
}
