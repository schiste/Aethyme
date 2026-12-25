//! Where a session's work is proven to have gone.

use super::*;

impl Broker {
    /// The commits cleanup judges a session's work against: the primary
    /// checkout's HEAD, the integration tip and the configured upstream,
    /// sorted and deduplicated.
    pub(crate) fn cleanup_delivery_targets(&self) -> Result<Vec<String>, BrokerOpError> {
        let mut delivery_targets = vec![self.repo.head_commit()?];
        if let Some(integration) = self.integration_tip() {
            delivery_targets.push(integration);
        }
        if let Some((_upstream, head)) = self.repo.tracking_upstream() {
            delivery_targets.push(head);
        }
        delivery_targets.sort();
        delivery_targets.dedup();
        Ok(delivery_targets)
    }

    /// Whether a session's work is represented on a delivery target.
    ///
    /// Two kinds of evidence answer this, and both are needed. Ancestry is the
    /// primary one: it is cheap, always available, and needs no prior record.
    /// It is also blind to a squash merge, which rewrites the SHA so the
    /// session's commits appear nowhere in the target's history even though
    /// its content is there -- and a session that merged that way is left
    /// uncleanable forever (#164). A recorded representation covers exactly
    /// that gap, so it is consulted only when ancestry comes up short.
    pub(in super::super) fn cleanup_provenance(
        &self,
        session: &Session,
        session_head: &str,
        delivery_targets: &[String],
    ) -> Result<(CleanupProvenance, String), BrokerOpError> {
        let mut landing_cache = crate::representation::LandingVerdictCache::default();
        self.cleanup_provenance_with_cache(
            session,
            session_head,
            delivery_targets,
            &mut landing_cache,
        )
    }

    pub(super) fn cleanup_provenance_with_cache(
        &self,
        session: &Session,
        session_head: &str,
        delivery_targets: &[String],
        landing_cache: &mut crate::representation::LandingVerdictCache,
    ) -> Result<(CleanupProvenance, String), BrokerOpError> {
        let (mut provenance, reason) =
            self.cleanup_provenance_from_ancestry(session, session_head, delivery_targets)?;
        if matches!(
            provenance.representation,
            CleanupRepresentation::Represented
        ) {
            return Ok((provenance, reason));
        }
        let Some(evidence) =
            self.recorded_representation_evidence(session, session_head, delivery_targets)?
        else {
            // A live remote ref is independent durability evidence: the
            // commits exist on a remote, so this directory is not where the
            // work lives.
            if let Some((remote_ref, tracked)) = self.remote_durability_evidence(session_head) {
                provenance.representation = CleanupRepresentation::Represented;
                provenance.pending_commit_count = 0;
                provenance.represented_on = Some(tracked.clone());
                return Ok((
                    provenance,
                    format!(
                        "session head {} is reachable from {}, verified current against the remote",
                        short_commit(session_head),
                        remote_ref
                    ),
                ));
            }
            // The predicate the representation scan and the cleanup audit use
            // (#408). Without it the audit called rebased-then-merged work
            // `in_target` while this plan held the same worktree as unproven.
            // Every positive names fixed commits, so the plan digest over this
            // reason stays stable until a delivery target moves.
            if let Some((target, evidence, landed_by)) = self
                .landing_on_delivery_targets_with_cache(
                    session_head,
                    delivery_targets,
                    landing_cache,
                )?
            {
                provenance.representation = CleanupRepresentation::Represented;
                provenance.pending_commit_count = 0;
                provenance.represented_on = Some(target.clone());
                let by = landed_by
                    .as_deref()
                    .map(|commit| format!(" (landed by {})", short_commit(commit)))
                    .unwrap_or_default();
                provenance.represented_by_commit = landed_by;
                return Ok((
                    provenance,
                    format!(
                        "session head {} is represented on delivery target {} by {}{by}",
                        short_commit(session_head),
                        short_commit(&target),
                        evidence.as_str()
                    ),
                ));
            }
            return Ok((provenance, reason));
        };
        provenance.representation = CleanupRepresentation::Represented;
        provenance.pending_commit_count = 0;
        let reason = match evidence {
            RecordedRepresentationEvidence::Landed {
                representing,
                target,
            } => {
                let text = format!(
                    "recorded representation: session head {} landed as {} on delivery target {}",
                    short_commit(session_head),
                    short_commit(&representing),
                    short_commit(&target)
                );
                provenance.represented_on = Some(target);
                provenance.represented_by_commit = Some(representing);
                text
            }
            RecordedRepresentationEvidence::AlreadyHeld => format!(
                "recorded representation: the default branch already held the net content of \
                 session head {}",
                short_commit(session_head)
            ),
        };
        Ok((provenance, reason))
    }

    /// A recorded representation, when it proves this exact head landed.
    ///
    /// The record is evidence because of how narrowly it is bound: to one
    /// reviewed `(session, head)` pair, naming the one commit that carried the
    /// work. This checks that binding rather than the far weaker claim that
    /// the content turns up somewhere. A record written for a different head
    /// does not apply -- a session that has committed since is judged on its
    /// current head and finds nothing here -- and a representing commit that
    /// has not reached a delivery target proves nothing either.
    pub(in super::super) fn recorded_representation_evidence(
        &self,
        session: &Session,
        session_head: &str,
        delivery_targets: &[String],
    ) -> Result<Option<RecordedRepresentationEvidence>, BrokerOpError> {
        let Some(record) = self
            .store
            .session_representation(session.id, session_head)?
        else {
            return Ok(None);
        };
        let Some(representing) = record.representing_commit else {
            // Recorded with no carrying commit: the branch already held this
            // head's net content, so there is nothing left to locate.
            return Ok(Some(RecordedRepresentationEvidence::AlreadyHeld));
        };
        let Some(target) = delivery_targets
            .iter()
            .find(|target| self.repo.is_ancestor(&representing, target))
            .cloned()
        else {
            return Ok(None);
        };
        Ok(Some(RecordedRepresentationEvidence::Landed {
            representing,
            target,
        }))
    }
}
