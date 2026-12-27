//! Why a session does or does not count as landed.

use super::*;

impl Broker {
    /// [`Self::landed_session_decline`]; with `use_memo` false a remembered
    /// landing is not trusted and the search runs again, as it does under
    /// the claims before a close that rested on one. `session_deadline` is
    /// the one session deadline of this judgement (the earlier of the pass
    /// deadline and the session's budget); `deadline` the pass's own.
    /// `clean_rechecked_under_claims` leaves out proof 3's worktree-clean
    /// listing: the caller is the reproof before the claims, and
    /// [`Self::landed_proof_still_holds`] lists the same uncommitted,
    /// untracked, in-progress and stash evidence under the claims, right
    /// before the close, so the first listing only duplicates the last one.
    /// Not honoured when `ignored_directory_sweep` is on: the recheck does
    /// not list ignored content.
    pub(super) fn landed_session_decline_with_memo(
        &self,
        session: &crate::Session,
        deadline: Option<std::time::Instant>,
        session_deadline: Option<std::time::Instant>,
        use_memo: bool,
        clean_rechecked_under_claims: bool,
    ) -> Result<LandedProof, LandedSessionDecline> {
        // Every Git child of the proof (the content search and the proof-3
        // listings alike) stops at the session deadline.
        let _git_deadline = session_deadline.map(crate::git::limit_git_until);
        let out_of_budget =
            || session_deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline);
        // Which bound ran out: the pass (stop the lane, resume here later) or
        // only this session (keep it and move on).
        let exhausted = || {
            if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
                LandedSessionDecline::BudgetExhausted
            } else {
                LandedSessionDecline::ProofTimedOut
            }
        };
        let unknown = |reason| {
            if out_of_budget() { exhausted() } else { reason }
        };
        self.landed_session_preconditions(session)?;
        if out_of_budget() {
            return Err(exhausted());
        }
        // A park that held unsaved work (edits, untracked files, commits off
        // the branch) lives in its snapshot: landing the branch says nothing
        // about it, so it is never closed as clean.
        if self.parked_holds_unsaved_work(session) {
            return Err(LandedSessionDecline::WorktreeUnclean);
        }
        let worktree = std::path::Path::new(&session.worktree_path);
        // A parked session has no checkout: its recorded head, which the
        // kept branch still holds, stands in for the checkout's HEAD.
        let parked_head = self.parked_head(session);
        let (checkout, head) = {
            let _span = crate::phase_telemetry::span("landed_proof_checkout_read");
            if let Some(head) = parked_head.clone() {
                let checkout = crate::git::GitRepo::discover(self.main_root())
                    .map_err(|_| unknown(LandedSessionDecline::WorktreeUnavailable))?;
                (checkout, head)
            } else {
                let checkout = crate::git::GitRepo::discover(worktree)
                    .map_err(|_| unknown(LandedSessionDecline::WorktreeUnavailable))?;
                let head = checkout
                    .head_commit()
                    .map_err(|_| unknown(LandedSessionDecline::WorktreeUnavailable))?;
                (checkout, head)
            }
        };
        let Some((upstream_ref, upstream)) = self.repo_handle().upstream_default() else {
            return Err(LandedSessionDecline::NoLandingEvidence);
        };
        let representation = self
            .store_ref()
            .session_representation(session.id, &head)
            .map_err(|_| LandedSessionDecline::LandingUnknown)?;
        let represented_upstream = representation.as_ref().is_some_and(|record| {
            (record.representing_ref == upstream_ref
                || record.representing_ref == format!("refs/remotes/{upstream_ref}"))
                && record
                    .representing_commit
                    .as_deref()
                    .is_some_and(|commit| self.repo_handle().is_ancestor(commit, &upstream))
        });
        let mut evidence = "representation";
        let mut memoized = false;
        if !represented_upstream {
            let merged_pull_request = self
                .store_ref()
                .session_has_merged_pull_request_link(session.id)
                .map_err(|_| LandedSessionDecline::LandingUnknown)?;
            // A session that never committed and never merged a pull request
            // has no work of its own to have landed; retiring it is the
            // abandonment window's call.
            if !merged_pull_request && session.diff_base.as_deref() == Some(head.as_str()) {
                return Err(LandedSessionDecline::NoSessionCommits);
            }
            let on_upstream = self
                .repo_handle()
                .is_ancestor_checked(&head, &upstream)
                .map_err(|_| unknown(LandedSessionDecline::LandingUnknown))?;
            if !merged_pull_request && !on_upstream && representation.is_none() {
                return Err(LandedSessionDecline::NoLandingEvidence);
            }
            let memo_key = landed_search_memo_key(session.id);
            let memo_value = format!("{head} {upstream}");
            let memo_hit = !on_upstream && {
                let recorded = self.store_ref().meta_get(&memo_key).ok().flatten();
                match recorded.as_deref() {
                    Some(recorded) if recorded == memo_value => true,
                    other => {
                        crate::phase_telemetry::add(
                            landed_search_memo_miss_counter(other, &head, &upstream),
                            std::time::Duration::ZERO,
                        );
                        false
                    }
                }
            };
            if memo_hit {
                crate::phase_telemetry::add(
                    "landed_landing_search_memo_skipped",
                    std::time::Duration::ZERO,
                );
                return Err(LandedSessionDecline::NotLanded);
            }
            if out_of_budget() {
                return Err(exhausted());
            }
            // A head already proved landed against an earlier default-branch
            // tip stays landed on any later tip: the default branch only moves
            // forward. One ancestry check replaces the content search.
            // The memo is bound to the head, the tip it was proved against
            // and the session's pull-request evidence (a new, reopened or
            // re-merged pull request changes the fingerprint).
            let landed_key = landed_proof_memo_key(session.id);
            let pull_request_fingerprint = self.pull_request_fingerprint(session.id);
            let remembered = self
                .store_ref()
                .meta_get(&landed_key)
                .ok()
                .flatten()
                .filter(|_| use_memo)
                .and_then(|value| {
                    let mut parts = value.split(' ');
                    let (recorded_head, recorded_tip, recorded_evidence, recorded_prs) =
                        (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
                    (recorded_head == head
                        && recorded_prs == pull_request_fingerprint
                        && self.repo_handle().is_ancestor(recorded_tip, &upstream))
                    .then_some(if recorded_evidence == "ancestry" {
                        "ancestry"
                    } else {
                        "content"
                    })
                });
            if let Some(recorded) = remembered {
                crate::phase_telemetry::add("landed_landing_memo_hit", std::time::Duration::ZERO);
                evidence = recorded;
                memoized = true;
            }
            let queue = self
                .store_ref()
                .latest_merge_queue_for_session_and_head(session.id, &head)
                .map_err(|_| LandedSessionDecline::LandingUnknown)?;
            // The fetched default branch already contains this head: that is
            // the whole landing. The delivery read below asks the older
            // targets (the primary checkout, the retired integration branch)
            // first, and the content search over them ran past every budget
            // on the busiest repository, so a merged session was never judged.
            let on_default_tip = on_upstream
                && remembered.is_none()
                && self.remote_tracking_default_tip().as_deref() == Some(upstream.as_str());
            if on_default_tip {
                crate::phase_telemetry::add(
                    "landed_landing_search_skipped_on_default",
                    std::time::Duration::ZERO,
                );
                evidence = "ancestry";
            }
            let landed = remembered.is_some() || on_default_tip || {
                let _span = crate::phase_telemetry::span("landed_landing_search");
                // A Git call the deadline stopped inside the search can read
                // as "not delivered" (an ancestry check that answers false
                // on error): any timeout makes the search inconclusive.
                let timeouts_before = crate::git::git_timeout_generation();
                let delivery = self
                    .head_delivery_for_landing(session, &checkout, &head, &queue)
                    .map_err(|_| unknown(LandedSessionDecline::LandingUnknown))?;
                if crate::git::git_timeout_generation() != timeouts_before {
                    crate::phase_telemetry::add(
                        "landed_landing_search_timed_out",
                        std::time::Duration::ZERO,
                    );
                    return Err(stopped_listing_decline(
                        deadline,
                        session_deadline,
                        LandedSessionDecline::LandingUnknown,
                    ));
                }
                // Only the fetched default branch counts here: a local
                // integration commit is not a landing a pull-request
                // repository recognises.
                if delivery.on_remote_default {
                    evidence = "ancestry";
                } else {
                    evidence = "content";
                }
                delivery.on_remote_default || delivery.default_landing.is_some()
            };
            if landed && remembered.is_none() {
                crate::warn_unrecorded(
                    "remember a landed session head",
                    self.store_ref().meta_set(
                        &landed_key,
                        &format!("{head} {upstream} {evidence} {pull_request_fingerprint}"),
                    ),
                );
            }
            if !landed {
                if out_of_budget() {
                    return Err(exhausted());
                }
                crate::warn_unrecorded(
                    "remember an unlanded session head",
                    self.store_ref().meta_set(&memo_key, &memo_value),
                );
                return Err(LandedSessionDecline::NotLanded);
            }
        }
        let policy = crate::auto_cleanup::AutoCleanupPolicy::load(self.main_root())
            .map_err(|_| LandedSessionDecline::PolicyUnavailable)?;
        if out_of_budget() {
            return Err(exhausted());
        }
        let clean = if parked_head.is_some() {
            // Nothing uncommitted can exist: the park's snapshot held
            // nothing beyond its HEAD (a park that held more was declined
            // above and has no `parked_head`).
            Ok(None)
        } else if clean_rechecked_under_claims && !policy.ignored_directory_sweep {
            crate::phase_telemetry::add(
                "landed_reproof_clean_step_skipped",
                std::time::Duration::ZERO,
            );
            Ok(None)
        } else {
            // Proof 3, timed on its own: an uncommitted-path listing that
            // crawled on a loaded host was the untimed part of `landed_proof`.
            // Closing deletes nothing, so by default the proof asks only what
            // a close can lose: uncommitted or untracked paths, an operation
            // in progress, a stash. Ignored content is then the checkout
            // removal lanes' question (automatic removal and checkout
            // retirement list and classify it before deleting). The ignored
            // listing walks every dependency and build directory: on the
            // busiest repository it took 45 s per checkout against 0.1 s
            // without it, so proofs ran out of budget or were kept for
            // regenerable leftovers instead of closing.
            //
            // One deleting lane does not classify: with `[cleanup]
            // ignored_directory_sweep = true` the artifact sweep deletes the
            // ignored directories of closed checkouts in place, unwitnessed
            // and unarchived. A repository that opts into it keeps the
            // ignored-content check here, so a close never exposes unknown
            // ignored content to that sweep.
            let _span = crate::phase_telemetry::span("landed_proof_worktree_clean");
            if policy.ignored_directory_sweep {
                crate::phase_telemetry::add(
                    "landed_proof_ignored_checked_for_sweep",
                    std::time::Duration::ZERO,
                );
                crate::auto_cleanup::unclean_reason(
                    worktree,
                    Some(session.branch.as_str()),
                    self.main_root(),
                    &policy,
                )
            } else {
                let probed = crate::worktree_status_activity::probed_just_before(worktree);
                let started = std::time::Instant::now();
                let clean = crate::auto_cleanup::uncommitted_reason(
                    worktree,
                    Some(session.branch.as_str()),
                    self.main_root(),
                    &policy,
                );
                crate::phase_telemetry::add_keyed(
                    "landed_proof_worktree_clean_by_probe",
                    probed,
                    started.elapsed(),
                );
                clean
            }
        };
        if clean.is_err() && out_of_budget() {
            crate::phase_telemetry::add(
                "landed_proof_worktree_clean_timed_out",
                std::time::Duration::ZERO,
            );
        }
        match clean {
            Ok(None) => Ok(LandedProof {
                head,
                upstream_tip: upstream,
                evidence,
                memoized,
            }),
            Ok(Some(reason)) => {
                // Which kind of content keeps it: the next reading of the
                // worker metrics can tell untracked work from ignored leftovers.
                crate::phase_telemetry::add(
                    worktree_unclean_counter(crate::auto_cleanup::kept_reason_code(&reason)),
                    std::time::Duration::ZERO,
                );
                Err(LandedSessionDecline::WorktreeUnclean)
            }
            // A listing that failed is no verdict on the checkout.
            Err(_) => Err(stopped_listing_decline(
                deadline,
                session_deadline,
                LandedSessionDecline::WorktreeUnavailable,
            )),
        }
    }
}
