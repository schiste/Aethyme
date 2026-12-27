//! Verifying a batch once a slot is held.

use super::*;

impl Broker {
    pub(super) fn verify_batch_in_slot(
        &mut self,
        coordinator_id: i64,
        request: BatchRequest,
        cache: crate::gates::CachePolicy,
        execution: Option<QueuedBatchExecution<'_>>,
    ) -> Result<BatchVerification, BrokerOpError> {
        let admission = crate::phase_telemetry::span("submit_batch_admission");
        let mut report = BatchVerification::new(request);
        let coordinator = self.store_ref().session(coordinator_id)?;
        if coordinator.status.is_closed() {
            return Err(batch_refusal(
                coordinator_id,
                "the coordinator session is closed",
            ));
        }
        if crate::git::repository_routing_environment_overridden() {
            return Err(batch_refusal(
                coordinator_id,
                "Git routing or configuration is overridden",
            ));
        }
        self.check_submission_root_before_planning()?;
        let main = self.main_root_path();
        let repo = GitRepo::discover(&main)?;
        let root_plan = self.worktree_root_plan()?;
        let mut standalone_slot;
        // The pool a slot handed back by the gates is re-acquired from.
        let (slot, verifier, progress, namespace, size) = if let Some(execution) = execution {
            (
                execution.slot,
                execution.verifier,
                execution.progress,
                MERGE_VERIFICATION_NAMESPACE,
                MERGE_VERIFICATION_SLOTS,
            )
        } else {
            let Some(slot) =
                crate::verification::ExactTreeVerificationSlot::try_acquire_with_worktree_root_plan(
                    &main,
                    "merge-batch",
                    &root_plan,
                )?
            else {
                report.state = "busy";
                return Ok(report);
            };
            standalone_slot = Some(slot);
            (&mut standalone_slot, coordinator_id, None, "merge-batch", 1)
        };
        let Some(history) =
            capture_submission_plan_history_view(&main, self.repo_handle(), self.store_ref())
        else {
            return Err(batch_refusal(
                coordinator_id,
                "the coordinated history view could not be proven",
            ));
        };
        if !self.batch_is_current(&repo, &report.base, &report.members)? {
            return Ok(report);
        }
        self.require_trusted_policy_at_commit(&report.base, Some(coordinator_id))?;
        drop(admission);

        let compose = crate::phase_telemetry::span("submit_batch_compose");
        let mut tip = report.base.clone();
        let mut parents = vec![report.base.as_str()];
        let attribution = crate::attribution::Attribution::broker_only();
        let base_seconds = repo.oldest_commit_time_ms(&[&report.base]).ok_or_else(|| {
            batch_refusal(coordinator_id, "cannot read the exact base commit date")
        })? / 1000;
        let date = format!("@{base_seconds} +0000");
        let mut inputs = BTreeSet::new();
        let mut pending_messages = Vec::new();
        for member in &report.members {
            let ownership = self.audit_submit_ownership(member.session_id)?;
            if !ownership.ok {
                return Err(BrokerOpError::OwnershipViolation {
                    summary: ownership.failure_summary(),
                    report: Box::new(ownership),
                });
            }
            let session = self.store_ref().session(member.session_id)?;
            let plan = self.build_submission_plan(&session, &member.head, &report.base)?;
            let actual: BTreeSet<_> = repo
                .commits_excluding_oldest(&member.head, &report.base)?
                .into_iter()
                .collect();
            let pending_order = plan.pending_owned_commit_ids();
            let pending: BTreeSet<_> = pending_order.iter().cloned().collect();
            if !plan.safe
                || actual.is_empty()
                || actual != pending
                || !repo.is_ancestor_checked(&report.base, &member.head)?
                || !inputs.is_disjoint(&pending)
            {
                return Err(batch_refusal(
                    member.session_id,
                    "batch requires independent, wholly owned pending commits based on the exact default branch. Sync or submit this session individually",
                ));
            }
            inputs.extend(pending);
            for commit in pending_order {
                pending_messages.push(repo.commit_message(&commit)?);
            }
            let first_member = parents.len() == 1;
            parents.push(&member.head);
            if first_member {
                tip.clone_from(&member.head);
                continue;
            }
            let merged = repo.merge_tree_with_base(&report.base, &tip, &member.head)?;
            if !merged.conflicts.is_empty() {
                report.state = "conflict";
                report.tree = None;
                report.conflicting_session = Some(member.session_id);
                report.conflict_paths = merged.conflicts;
                return Ok(report);
            }
            let mut message =
                String::from("chore(broker): combine published session heads for verification");
            if parents.len() == report.members.len() + 1 {
                append_verification_contract(&mut message, &pending_messages.join("\n"));
            }
            tip = repo.commit_tree_with_date(
                &merged.tree,
                &parents,
                &message,
                &attribution,
                Some(&date),
            )?;
            report.tree = Some(merged.tree);
        }
        let tree = report
            .tree
            .as_deref()
            .expect("batch has at least two members");
        if tree == repo.commit_tree_id(&report.base)? {
            report.state = "no_candidate_changes";
            return Ok(report);
        }
        let changed = repo.gate_scope_changed_between(&report.base, &tip)?;
        let gates = self.load_and_sync_gates_at_commit(&report.base)?;
        let graph_policy =
            crate::graph_integrity::load_graph_policy_at_commit(&repo, &report.base)?;
        drop(compose);

        let checkout = crate::phase_telemetry::span("submit_batch_checkout");
        let candidate = slot
            .as_mut()
            .expect("the verifier holds its slot until the gates run")
            .materialize(&repo, &tip)?;
        if !self.batch_is_current(&repo, &report.base, &report.members)?
            || validate_submission_history_view(
                &main,
                self.repo_handle(),
                self.store_ref(),
                &history,
            )
            .is_err()
        {
            return Ok(report);
        }
        drop(checkout);

        let verify = crate::phase_telemetry::span("submit_batch_verify");
        let graph = crate::graph_integrity::verify_disposable_checkout_of_tree(
            &candidate,
            &graph_policy,
            tree,
        );
        report.graph_advice = graph.advice();
        if let Some(path) = self.session_scratch_dir(verifier) {
            crate::session_scratch::remember_for_commands(verifier, &path);
        }
        if let Some(progress) = progress {
            progress.subphase("executing gates");
        }
        let storage = self.storage_context().gate_storage_locations();
        let trash = self.verification_slot_trasher(verifier);
        let handoff = crate::verification::PooledSlotHandoff::new(
            slot, &main, namespace, size, &root_plan, &tip, progress,
        )
        .with_trash(&trash);
        let gates_run = crate::gates::run_affected_for_submit_in(
            self.store(),
            &main,
            &candidate,
            gates.as_deref().unwrap_or_default(),
            &changed,
            &report.base,
            Some(verifier),
            cache,
            progress,
            storage,
            Some(&handoff),
        );
        handoff.record_telemetry();
        report.gates = gates_run?;
        if let Some(slot) = slot.as_mut() {
            slot.cleanup();
        }
        drop(verify);

        let _finalize = crate::phase_telemetry::span("submit_batch_revalidate");
        if !self.batch_is_current(&repo, &report.base, &report.members)?
            || validate_submission_history_view(
                &main,
                self.repo_handle(),
                self.store_ref(),
                &history,
            )
            .is_err()
        {
            return Ok(report);
        }
        report.candidate = Some(tip);
        report.state = if gates.is_none() {
            "no_gate_configuration"
        } else if report.gates.is_empty() {
            "no_gates_triggered"
        } else {
            match gate_verdict(&report.gates) {
                GateVerdict::Passed => "verified",
                GateVerdict::Deferred => "deferred",
                GateVerdict::Failed => "failed",
            }
        };
        Ok(report)
    }
}
