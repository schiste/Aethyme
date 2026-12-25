//! Submissions whose replay changes nothing.

use super::*;

impl Broker {
    /// Whether replaying this submission onto its verification base leaves the
    /// base's tree unchanged, with what was computed to learn it.
    ///
    /// A probe, never a verdict on anything else: every failure, conflict or
    /// doubt answers `None` and the ordinary path decides, reporting its own
    /// errors in its own order. Primary-checkout sessions are excluded because
    /// their submit must still gate and record main's movement.
    pub(super) fn content_empty_submission(
        &mut self,
        session: &crate::types::Session,
        head: &str,
    ) -> Option<ContentEmptySubmission> {
        let _span = crate::phase_telemetry::span("content_empty_probe");
        if Path::new(&session.worktree_path) == self.main_root_path() {
            return None;
        }
        let verification = self.submission_base().ok()?;
        let base_tree = self
            .repo_handle()
            .commit_tree_id(&verification.commit)
            .ok()?;
        // One plain merge simulation screens out every submission that still
        // carries content, so those pay nothing more here: planning reads the
        // patch history of both sides and must run only once for them.
        let screen = self
            .repo_handle()
            .merge_tree_simulate(&verification.commit, head)
            .ok()?;
        if !screen.conflicts.is_empty() || screen.tree != base_tree {
            return None;
        }
        // The screen merges everything since the merge base; the verdict that
        // is recorded comes from the same plan and replay submit always uses.
        let plan = self
            .build_submission_plan(session, head, &verification.commit)
            .ok()?;
        let replay = self.replay_submission_plan(&plan).ok()?;
        if !replay.conflicts.is_empty() {
            return None;
        }
        (replay.tree == base_tree).then_some(ContentEmptySubmission {
            verification,
            plan,
            tree: replay.tree,
        })
    }

    /// Record a submission the probe found content-empty, without the lease
    /// audit or a second plan.
    ///
    /// The outcome is recorded against exactly the base and tree the probe
    /// compared, so it stays true even if the base moves meanwhile. The lease
    /// audit is skipped because it guards paths a submission would change, and
    /// this one changes none. Trust, checkout identity, the lifecycle claim and
    /// the queue row are kept as on the ordinary path.
    pub(super) fn submit_content_empty(
        &mut self,
        session: &crate::types::Session,
        checkout: &GitRepo,
        head: &str,
        empty: ContentEmptySubmission,
    ) -> Result<SubmitOutcome, BrokerOpError> {
        let _span = crate::phase_telemetry::span("content_empty_fast_path");
        let ContentEmptySubmission {
            verification,
            plan,
            tree,
        } = empty;
        let base = verification.commit.clone();
        self.require_trusted_policy_at_commit(&base, Some(session.id))?;
        require_session_checkout_identity(session, checkout, Some(head))?;
        let lifecycle_claim = self.claim_worktree_lifecycle()?;
        self.prepare_worktree_root_for_submission()?;
        let entry = self.store().submit(session.id, head, &base)?;
        drop(lifecycle_claim);
        self.supersede_older_entries(session.id, entry.id)?;
        self.store()
            .set_merge_status(entry.id, MergeStatus::Simulating, None, None)?;
        let mut outcome = self.record_content_empty(&entry, session, &base, &tree, plan)?;
        outcome.verified_against = Some(verification);
        Ok(outcome)
    }

    /// Record that a clean replay left the base's tree unchanged: supersede the
    /// entry as content-empty.
    pub(super) fn record_content_empty(
        &mut self,
        entry: &MergeQueueEntry,
        session: &crate::types::Session,
        base: &str,
        tree: &str,
        submission_plan: SubmissionPlan,
    ) -> Result<SubmitOutcome, BrokerOpError> {
        let details = serde_json::json!({
            "base": base,
            "reason": "submission produces no content change",
            "pending_session_owned_commits": submission_plan.pending_owned_commit_ids(),
        });
        self.store().record_content_empty_supersession(
            entry.id,
            base,
            tree,
            &details.to_string(),
        )?;
        clear_action_required(Path::new(&session.worktree_path));
        Ok(SubmitOutcome {
            entry: self.queue_entry(entry.id)?,
            submission_plan,
            conflicts: Vec::new(),
            conflict_details: Vec::new(),
            gate_outcomes: Vec::new(),
            graph_integrity: None,
            gate_verification: SubmissionGateVerification::not_run(),
            no_changes: true,
            lease_warnings: Vec::new(),
            verified_against: None,
            queued_batch: None,
            promoted: false,
            promotion_suppressed: None,
        })
    }
}
