//! Whether a session head has been delivered.

use super::*;

impl Broker {
    /// Where a session's HEAD stands against its delivery targets: the
    /// evidence `finish` refuses on when committed work is not yet delivered
    /// (#222). Read-only, so `broker unblock` can ask the same question
    /// before naming `finish` as the remedy for a stale lease (#637).
    pub(crate) fn head_delivery<'q>(
        &self,
        session: &Session,
        checkout: &GitRepo,
        head: &str,
        queue: &'q [MergeQueueEntry],
    ) -> Result<HeadDelivery<'q>, BrokerOpError> {
        self.head_delivery_counting(session, checkout, head, queue, true)
    }

    /// [`Self::head_delivery`] for the landing proof, which reads only
    /// `on_remote_default` and `default_landing`. The other delivery targets
    /// are not searched, so `head_is_delivered` is true only for work the
    /// fetched default branch holds or a recorded representation, and the
    /// count of unsubmitted commits (a submission plan and a `rev-list`,
    /// spent only when the head is not delivered) is left at 0.
    pub(crate) fn head_delivery_for_landing<'q>(
        &self,
        session: &Session,
        checkout: &GitRepo,
        head: &str,
        queue: &'q [MergeQueueEntry],
    ) -> Result<HeadDelivery<'q>, BrokerOpError> {
        self.head_delivery_counting(session, checkout, head, queue, false)
    }

    fn head_delivery_counting<'q>(
        &self,
        session: &Session,
        checkout: &GitRepo,
        head: &str,
        queue: &'q [MergeQueueEntry],
        count_unsubmitted: bool,
    ) -> Result<HeadDelivery<'q>, BrokerOpError> {
        let session_id = session.id;
        let latest_for_head = queue
            .iter()
            .rev()
            .find(|entry| entry.session_id == session_id && entry.head_commit == head);
        let latest_for_session = queue
            .iter()
            .rev()
            .find(|entry| entry.session_id == session_id);
        let visible_entry = latest_for_head.or(latest_for_session);

        // Finish, cleanup, and integration reconciliation share the same
        // landing proof. Finish keeps #152's explicit confirmation gate for
        // non-ancestry deliveries: a content or patch match is a candidate,
        // not permission to delete the only worktree, until it is recorded --
        // except on the fetched default branch of a repository that does not
        // promote, where a merged pull request is the only landing there is.
        // An adopted session can use the primary checkout itself. Its own
        // HEAD must not count as proof that its commits were delivered; only
        // independent integration and upstream refs can establish that.
        let delivery_targets =
            if std::path::Path::new(&session.worktree_path) == self.main_root.as_path() {
                let mut targets = Vec::new();
                if let Some(integration) = self.integration_tip() {
                    targets.push(integration);
                }
                if let Some((_, upstream)) = self.repo.tracking_upstream() {
                    targets.push(upstream);
                }
                targets.sort();
                targets.dedup();
                targets
            } else {
                self.cleanup_delivery_targets()?
            };
        // Unlike a historical queue status, a representation record only
        // counts when its carrying commit is still reachable from a current
        // delivery target.
        let representation_evidence =
            self.recorded_representation_evidence(session, head, &delivery_targets)?;
        let representation = if representation_evidence.is_some() {
            self.store.session_representation(session_id, head)?
        } else {
            None
        };
        // A record is bound to this exact head and remains valid only while
        // its carrying commit is reachable from a current delivery target.
        // Once checked above it is sufficient for finish; avoid a potentially
        // expensive historical search for the same evidence.
        // A session that only republishes its starting tree has no net work
        // to land. Require both a true ancestor baseline and a live remote
        // containing this exact head; this is durability, not delivery.
        let remotely_durable_no_net = if representation.is_none() {
            if let Some(base) = session.diff_base.as_deref() {
                self.repo.is_ancestor_checked(base, head)?
                    && self.repo.commit_tree_id(base)? == self.repo.commit_tree_id(head)?
                    && self.remote_durability_evidence(head).is_some()
            } else {
                false
            }
        } else {
            false
        };
        // The landing proof is decided on the fetched default branch alone,
        // which `default_branch_landing` searches below when nothing was
        // searched here. The integration branch is frozen: against it a
        // session seems to change every file the default branch changed since
        // (11,000 to 14,000 on the busiest repository), and reading those
        // spent the whole budget before the default branch was reached.
        let searched: &[String] = if count_unsubmitted {
            &delivery_targets
        } else {
            &[]
        };
        let landing = if representation.is_some() || remotely_durable_no_net {
            None
        } else {
            self.landing_on_delivery_targets(head, searched)?
        };

        // A promoted queue row is a trusted acceptance only while both its
        // recorded promotion commit and this exact session head still have
        // shared landing evidence on current targets. A later squash that
        // overwrote the contribution cannot keep a historical `Promoted` row
        // alive as delivery evidence.
        let queued_merge_commit = latest_for_head
            .and_then(|entry| entry.details_json.as_deref())
            .and_then(|details| serde_json::from_str::<serde_json::Value>(details).ok())
            .and_then(|details| {
                details
                    .get("merge_commit")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_string)
            });
        let accepted_integration_commit = session
            .accepted_integration_commit
            .as_deref()
            .or(queued_merge_commit.as_deref());
        let accepted_commit_is_current = accepted_integration_commit.is_some_and(|accepted| {
            delivery_targets
                .iter()
                .any(|target| self.repo.is_ancestor(accepted, target))
        });
        let queue_accepts_head = latest_for_head.is_some_and(|entry| {
            matches!(
                entry.status,
                MergeStatus::Promoted | MergeStatus::ExternallyLanded
            )
        }) || session.accepted_session_head.as_deref() == Some(head);
        // Exact ancestry on a current delivery target proves that this
        // worktree HEAD is already present there. Content/patch matches remain
        // gated on accepted queue evidence, a recorded representation, or (in
        // a repository that does not promote) the fetched default branch.
        let ancestry_proves_delivery = landing
            .as_ref()
            .is_some_and(|(_, evidence, _)| evidence == &crate::LandingEvidence::Ancestry);
        let submitted_head_is_delivered = ancestry_proves_delivery
            || (queue_accepts_head && accepted_commit_is_current && landing.is_some());
        // A repository that does not promote lands work only by pull request,
        // and a squash leaves the content as the only evidence: no queue row
        // there is ever accepted. The fetched default branch holding the
        // session's net content is the landing itself, and the work is on the
        // remote, so it needs no further confirmation. It is asked even when
        // ancestry already proved delivery, since a merge commit lands work
        // too and its verified rows become terminal the same way. `landing`
        // was searched whenever it is consulted here, except for the landing
        // proof, whose search happens in this call.
        let default_landing = if representation.is_some() || remotely_durable_no_net {
            None
        } else {
            self.default_branch_landing(head, landing.as_ref(), searched)?
        };

        let remote_default_tip = self.remote_tracking_default_tip();
        let on_remote_default = if let Some(tip) = remote_default_tip.as_ref() {
            // This flag accepts ancestry only. A full landing search cannot
            // make a squash or rebase satisfy it, and can repeat the expensive
            // search already performed for the same target above.
            self.repo.is_ancestor_checked(head, tip)?
        } else {
            false
        };
        let head_is_delivered = submitted_head_is_delivered
            || representation.is_some()
            || on_remote_default
            || default_landing.is_some();
        let unsubmitted_commits = if head_is_delivered || remotely_durable_no_net {
            0
        } else if !count_unsubmitted {
            crate::phase_telemetry::add(
                "head_delivery_unsubmitted_count_skipped",
                std::time::Duration::ZERO,
            );
            0
        } else {
            let _span = crate::phase_telemetry::span("head_delivery_unsubmitted_count");
            // Local promotion is retired, so the integration branch is a
            // frozen ref that falls further behind the default branch every
            // day (29,377 commits on Mockup). The plan walks and patch-hashes
            // every commit between it and HEAD, which ran ten minutes and hit
            // its deadline there; past the bound the plain count below is the
            // answer the plan would only have refined.
            let integration_head = self.integration_tip().filter(|integration_head| {
                let bounded = self.plan_walk_is_bounded(integration_head, head);
                if !bounded {
                    crate::phase_telemetry::add(
                        "head_delivery_plan_skipped_unbounded",
                        std::time::Duration::ZERO,
                    );
                }
                bounded
            });
            let pending_from_plan = integration_head.as_deref().and_then(|integration_head| {
                self.build_submission_plan(session, head, integration_head)
                    .ok()
                    .filter(|plan| plan.safe)
                    .map(|plan| {
                        plan.pending_owned_commit_ids()
                            .into_iter()
                            .filter(|commit| {
                                !remote_default_tip
                                    .as_deref()
                                    .is_some_and(|tip| self.repo.is_ancestor(commit, tip))
                            })
                            .count() as u64
                    })
            });
            if let Some(pending) = pending_from_plan.filter(|pending| *pending > 0) {
                pending
            } else {
                let base = session
                    .diff_base
                    .clone()
                    .or_else(|| crate::merge::session_baseline(checkout, &self.baseline_refs()))
                    .unwrap_or_else(|| "HEAD".to_string());
                checkout.commit_count_between(&base, "HEAD")?
            }
        };
        Ok(HeadDelivery {
            latest_for_head,
            visible_entry,
            head_is_delivered,
            representation,
            on_remote_default,
            default_landing,
            unsubmitted_commits,
        })
    }

    /// Whether the submission plan's commit walks between `integration_head`
    /// and `head` stay within [`HEAD_DELIVERY_PLAN_WALK_BOUND`] in both
    /// directions. A walk that cannot be counted is not bounded.
    fn plan_walk_is_bounded(&self, integration_head: &str, head: &str) -> bool {
        [(integration_head, head), (head, integration_head)]
            .into_iter()
            .all(|(from, to)| {
                self.repo
                    .commit_count_between(from, to)
                    .is_ok_and(|count| count <= HEAD_DELIVERY_PLAN_WALK_BOUND)
            })
    }
}
