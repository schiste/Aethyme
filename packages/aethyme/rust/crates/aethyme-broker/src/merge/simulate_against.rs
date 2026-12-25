//! Simulating and gating one queue entry against a base.

use super::*;

impl Broker {
    pub(super) fn simulate_and_gate_against(
        &mut self,
        entry_id: i64,
        cache_policy: crate::gates::CachePolicy,
        simulation_base: SimulationBase,
        progress: Option<&crate::submit_progress::SubmitProgress>,
        prepared_plan: Option<PreparedSubmissionReuse>,
        coordinator: Option<i64>,
    ) -> Result<SubmitOutcome, BrokerOpError> {
        let SimulationBase { base, pre_refresh } = simulation_base;
        let entry = self
            .store()
            .merge_queue()?
            .into_iter()
            .find(|e| e.id == entry_id)
            .ok_or(crate::BrokerError::SessionNotFound(entry_id))?;
        let session = self.store().session(entry.session_id)?;
        // Re-simulation reaches here without submit (queue drain after another
        // promotion), and the base may have moved onto a new policy. Checked
        // before the entry changes state, so a refusal leaves it as it was.
        self.require_trusted_policy_at_commit(&base, Some(entry.session_id))?;
        #[cfg(test)]
        self.observe_submission_plan_test_phase(
            crate::broker::SubmissionPlanTestPhase::ConsumerStarting,
        );
        // A plan whose history view cannot be proven unchanged since it was
        // built is built again, here, against the freshly read base; a moved
        // base or session input rebuilds it too (`PreparedSubmissionPlan::
        // matches`). Nothing stale is reused.
        let main_root = self.main_root_path();
        let (prepared_plan, view) = match prepared_plan {
            Some(reuse) => match validate_submission_history_view(
                &main_root,
                self.repo_handle(),
                self.store_ref(),
                &reuse.history_view,
            ) {
                Ok(()) => (
                    Some(reuse.prepared),
                    HistoryViewRead::Read(reuse.history_view),
                ),
                Err(_) => {
                    crate::phase_telemetry::add(PLAN_REUSE_INVALIDATED, std::time::Duration::ZERO);
                    (None, self.read_consumer_history_view(&main_root))
                }
            },
            None => (None, self.read_consumer_history_view(&main_root)),
        };
        #[cfg(test)]
        self.observe_submission_plan_test_phase(
            crate::broker::SubmissionPlanTestPhase::ConsumerViewChecked,
        );

        if let Some(progress) = progress {
            progress.phase("simulating the merge");
        }
        // The replay and base tree are what gates verify, and their Git calls
        // honour replace refs and grafts: prove they ran under the view read
        // before them, or build and replay once more under a fresh reading
        // and prove that, or refuse. Never verify an unproven replay.
        let (submission_plan, simulation, base_tree) = match view {
            HistoryViewRead::NotApplicable(_) => {
                let replayed = self.plan_and_replay(prepared_plan, &entry, &session, &base)?;
                #[cfg(test)]
                self.observe_submission_plan_test_phase(
                    crate::broker::SubmissionPlanTestPhase::BaseTreeCaptured,
                );
                crate::phase_telemetry::add(REPLAY_VIEW_UNCOORDINATED, std::time::Duration::ZERO);
                replayed
            }
            HistoryViewRead::Read(snapshot) => {
                let replayed = self.plan_and_replay(prepared_plan, &entry, &session, &base)?;
                #[cfg(test)]
                self.observe_submission_plan_test_phase(
                    crate::broker::SubmissionPlanTestPhase::BaseTreeCaptured,
                );
                match validate_submission_history_view(
                    &main_root,
                    self.repo_handle(),
                    self.store_ref(),
                    &snapshot,
                ) {
                    Ok(()) => {
                        crate::phase_telemetry::add(
                            REPLAY_VIEW_VALIDATED,
                            std::time::Duration::ZERO,
                        );
                        replayed
                    }
                    Err(cause) => {
                        self.replay_once_more(&main_root, &entry, &session, &base, cause)?
                    }
                }
            }
            HistoryViewRead::Unavailable(cause) => {
                self.replay_once_more(&main_root, &entry, &session, &base, cause)?
            }
        };
        let main_checkout_session = Path::new(&session.worktree_path) == self.main_root_path();
        self.store()
            .set_merge_status(entry.id, MergeStatus::Simulating, None, None)?;

        if !simulation.conflicts.is_empty() {
            // Conflict: reject before any gate runs, name the blocking
            // session when a lease matches, and message the agent via a
            // file drop in its worktree (#21).
            let blocking = self.blocking_sessions(entry.session_id, &simulation.conflicts)?;
            let details = serde_json::json!({
                "conflicts": simulation.conflicts,
                "conflict_details": simulation.conflict_details,
                "blocking_sessions": blocking,
                "base": base,
            });
            self.store().set_merge_status(
                entry.id,
                MergeStatus::Conflict,
                Some(&simulation.tree),
                Some(&details.to_string()),
            )?;
            write_action_required(
                Path::new(&session.worktree_path),
                &entry,
                &simulation.conflict_details,
                &blocking,
                &base,
            );
            let entry = self.queue_entry(entry.id)?;
            return Ok(SubmitOutcome {
                entry,
                submission_plan,
                conflicts: simulation.conflicts,
                conflict_details: simulation.conflict_details,
                gate_outcomes: Vec::new(),
                graph_integrity: None,
                gate_verification: SubmissionGateVerification::not_run(),
                no_changes: false,
                lease_warnings: Vec::new(),
                verified_against: None,
                queued_batch: None,
                promoted: false,
                promotion_suppressed: None,
            });
        }

        // A clean replay that leaves integration's tree unchanged has
        // nothing to verify or promote. This is a normal terminal outcome
        // when every owned patch already landed (or is content-empty), and
        // a vital safety signal when a corrupted ownership baseline hid real
        // work: never manufacture a successful parent-tree promotion.
        // Primary-checkout sessions are the deliberate exception: the
        // follows-main refresh has already advanced integration to their
        // HEAD, and submit still needs to gate and record that externally
        // visible main movement.
        if simulation.tree == base_tree && !main_checkout_session {
            return self.record_content_empty(
                &entry,
                &session,
                &base,
                &simulation.tree,
                submission_plan,
            );
        }

        // Clean merge: materialize as a commit and run affected gates in the
        // stable, locked verification slot. The checkout is still disposable,
        // but its source path remains constant so build tools can reuse safe
        // path-sensitive fingerprints across queue entries.
        // Credit everyone in the chain: the human authors, the broker commits,
        // and the agent that did the work is named in a trailer.
        //
        // The session row is the ONLY source here. Promotion can run from a
        // different process than the agent's (another session's submit, or a
        // queue drain), so AETHYME_AGENT in this process would credit whoever
        // happened to trigger the merge. `start`/`adopt` resolve the env
        // fallback once, while it is still the right agent's environment.
        let agent = session
            .agent_identity
            .as_deref()
            .and_then(crate::attribution::Identity::parse);
        let attribution = crate::attribution::for_promote(&self.main_root_path(), agent);
        // The subject is a conventional commit so that
        // `aethyme repo lint-commit-message` accepts a broker promotion.
        // `chore` is honest: the substantive change is the session's own
        // commits, which the merge carries, not this integration commit.
        let mut verification_message = format!(
            "{}{}",
            promotion_subject(session.id, session.task.as_deref()),
            attribution.trailer_block()
        );
        let inputs = submission_plan.pending_owned_commit_ids();
        let pending_messages = inputs
            .iter()
            .map(|commit| self.repo_handle().commit_message(commit))
            .collect::<Result<Vec<_>, _>>()?
            .join("\n");
        append_verification_contract(&mut verification_message, &pending_messages);
        let candidate = mint_verification_candidate(
            self.repo_handle(),
            &base,
            inputs,
            &simulation.tree,
            &verification_message,
            &attribution,
            simulation.history_parent.as_deref(),
        )?;
        // Governed submissions require the candidate's own fresh receipts.
        let governed = knowledge::governed(self.repo_handle(), &candidate)?;
        let coordinator = coordinator.filter(|_| !governed);
        let cache_policy = if governed {
            crate::gates::CachePolicy::Bypass
        } else {
            cache_policy
        };
        let merge_commit = candidate.commit.as_str();
        let verify_base = pre_refresh.as_deref().unwrap_or(&base);
        let changed = self
            .repo_handle()
            .gate_scope_changed_between(verify_base, merge_commit)?;
        // One of a small pool of stable slots, not one repository-wide slot:
        // two sessions verifying different merged trees have no reason to
        // exclude each other, and a single slot made verification serial no
        // matter how many sessions were submitting. Promotion stays safe
        // because `promote` advances the ref only from the base it verified.
        //
        // The two other slot users (`graph-integrity`, `gate-doctor-probe`)
        // keep the repository-scoped slot: each verifies a single tree it has
        // just chosen, and serialising them against each other is correct --
        // they are diagnostics, not throughput.
        if let Some(progress) = progress {
            progress.phase(crate::submit_progress::PHASE_WAITING_FOR_SLOT);
        }
        let main_root = self.main_root_path();
        let worktree_root_plan = self.worktree_root_plan()?;
        let coordinator = coordinator.filter(|_| {
            entry.status == MergeStatus::Submitted
                && entry.details_json.is_none()
                && entry.base_commit == base
                && !main_checkout_session
        });
        let verification_slot = match self.admit_queued_verification(
            &main_root,
            &worktree_root_plan,
            &entry,
            &base,
            &submission_plan.merged_tree_paths,
            coordinator,
            cache_policy,
            progress,
        )? {
            batch::QueuedAdmission::Single(slot) => slot,
            batch::QueuedAdmission::Verified(receipt) => {
                let details = serde_json::json!({
                    "reason": "a waiting group was verified as a whole",
                    "queued_batch_candidate": receipt.candidate,
                });
                self.store().record_queued_batch_supersession(
                    entry.id,
                    entry.session_id,
                    &details.to_string(),
                )?;
                return Ok(SubmitOutcome {
                    entry: self.queue_entry(entry.id)?,
                    submission_plan,
                    conflicts: Vec::new(),
                    conflict_details: Vec::new(),
                    gate_outcomes: Vec::new(),
                    graph_integrity: None,
                    gate_verification: SubmissionGateVerification::not_run(),
                    no_changes: false,
                    lease_warnings: Vec::new(),
                    verified_against: None,
                    queued_batch: Some(receipt),
                    promoted: false,
                    promotion_suppressed: None,
                });
            }
        };
        if let Some(progress) = progress {
            progress.phase(crate::submit_progress::PHASE_VERIFYING);
        }
        // Owned through an `Option` so the gates can give the slot back while
        // they wait for admission and take another one before executing.
        let mut verification_slot = Some(verification_slot);
        let sim_worktree = verification_slot
            .as_mut()
            .expect("the slot was just admitted")
            .materialize(self.repo_handle(), merge_commit)?;
        // Verification policy comes from the base the change lands on, never
        // from the merged tree: otherwise a session could weaken or delete the
        // gates and graph policy that judge it. A policy change a session makes
        // applies to the submissions after it lands.
        if let Some(progress) = progress {
            progress.subphase("checking graph and selecting gates");
        }
        let selection_policy = crate::phase_telemetry::span("submit_selection_policy_load");
        let graph_policy =
            crate::graph_integrity::load_graph_policy_at_commit(self.repo_handle(), &base)?;
        let graph_policy_changed =
            crate::graph_integrity::load_graph_policy_at_commit(self.repo_handle(), merge_commit)
                .map_or(true, |merged| merged != graph_policy);
        drop(selection_policy);
        // The slot was just materialized from `merge_commit`, whose tree is
        // the simulated tree, and nothing has written to it since.
        let graph_integrity = {
            let _span = crate::phase_telemetry::span("submit_graph_integrity");
            crate::graph_integrity::verify_disposable_checkout_of_tree(
                &sim_worktree,
                &graph_policy,
                &simulation.tree,
            )
        };
        if graph_integrity.enforced {
            self.store().append_event(
                crate::events::GRAPH_INTEGRITY_CHECKED,
                Some(entry.session_id),
                Some(&crate::events::graph_integrity_checked_payload(
                    &graph_integrity,
                )),
            )?;
        }
        // Conflict-only brokering is valid: a repo with no gates.toml gets
        // textual merge simulation and promotion on clean merges, with zero
        // verification — recorded explicitly so nobody mistakes it for a
        // passing check run. A *malformed* gates.toml at the base stays a
        // hard error (broken intent, not absent intent).
        let gate_load = crate::phase_telemetry::span("submit_gate_definitions_load");
        let (gates, gate_configuration_present) = match self.load_and_sync_gates_at_commit(&base)? {
            Some(gates) => (gates, true),
            None => (Vec::new(), false),
        };
        let gate_policy_changed = self.repo_handle().config_toml_at_commit(&base, "gates")?
            != self
                .repo_handle()
                .config_toml_at_commit(merge_commit, "gates")?;
        drop(gate_load);
        if gate_policy_changed || graph_policy_changed {
            self.store().append_event(
                crate::events::MERGE_POLICY_DEFERRED,
                Some(entry.session_id),
                Some(&crate::events::merge_policy_deferred_payload(
                    &base,
                    gate_policy_changed,
                    graph_policy_changed,
                )),
            )?;
        }
        let configured_gates = gates.len();
        // A stale or unverifiable graph is recorded above and reported with
        // the submission; it never stops the gates or the promotion (#280).
        let storage = self.storage_context().gate_storage_locations();
        // Gate commands for this session get its scratch directory
        // (`AETHYME_SESSION_SCRATCH_DIR`) when it has one; none is created here.
        if let Some(path) = self.session_scratch_dir(entry.session_id) {
            crate::session_scratch::remember_for_commands(entry.session_id, &path);
        }
        if let Some(progress) = progress {
            progress.subphase("executing gates");
        }
        // A slot the gates give back goes to the trash in one rename, as the
        // final one does below, so it frees at once.
        let trash = self.verification_slot_trasher(entry.session_id);
        let handoff = crate::verification::PooledSlotHandoff::new(
            &mut verification_slot,
            &main_root,
            MERGE_VERIFICATION_NAMESPACE,
            MERGE_VERIFICATION_SLOTS,
            &worktree_root_plan,
            merge_commit,
            progress,
        )
        .with_trash(&trash);
        let gate_run_id = format!("submit:{}:{}", entry.id, simulation.tree);
        let proof_start = governed
            .then(|| knowledge::begin(self.store_ref()))
            .transpose()?;
        let gates_started = std::time::Instant::now();
        let gate_outcomes = crate::gates::run_affected_for_submit_in(
            self.store(),
            &main_root,
            &sim_worktree,
            &gates,
            &changed,
            verify_base,
            Some(entry.session_id),
            cache_policy,
            progress,
            storage,
            Some(&handoff),
        );
        handoff.record_telemetry();
        // One rename into the trash instead of Git deleting the whole tree
        // inline (21 s a submit on the busiest repository); Git's removal
        // stays the fallback. After a handoff this is the slot held now; a
        // slot given back was trashed (or cleaned up) when it was released.
        if let Some(slot) = verification_slot.as_mut()
            && !self.trash_verification_slot(slot.path(), entry.session_id)
        {
            slot.cleanup();
        }
        // Promotion may re-simulate another in-flight entry, and a stale
        // verification may recursively re-simulate this entry. Both paths
        // acquire the same stable slot. Release the non-reentrant flock
        // before either path is reachable or one process deadlocks itself.
        drop(verification_slot);
        if let Some(progress) = progress {
            progress.phase("recording the verdict");
        }
        let gate_outcomes = match gate_outcomes {
            Ok(outcomes) => outcomes,
            Err(error) => {
                let mut event = crate::audit::NewBrokerEvent::new(
                    crate::audit::BrokerStage::GateRun,
                    crate::audit::BrokerOutcome::Error,
                    i64::try_from(gates_started.elapsed().as_millis()).unwrap_or(i64::MAX),
                );
                event.session_id = Some(entry.session_id);
                event.base_target_sha = Some(base.clone());
                event.head_commit_sha = Some(candidate.commit.clone());
                event.files_touched_count = i64::try_from(changed.len()).unwrap_or(i64::MAX);
                event.metadata = serde_json::json!({
                    "gate_run_id": gate_run_id,
                    "queue_entry_id": entry.id,
                    "status": "error",
                    "failure_class": "gate_execution_error",
                });
                crate::warn_unrecorded(
                    "record failed submit gate telemetry",
                    self.store().record_broker_event(&main_root, event),
                );
                return Err(error);
            }
        };
        for outcome in &gate_outcomes {
            let mut event = crate::audit::NewBrokerEvent::new(
                crate::audit::BrokerStage::GateRun,
                if outcome.status.as_str() == "pass" {
                    crate::audit::BrokerOutcome::Ok
                } else {
                    crate::audit::BrokerOutcome::GateFailed
                },
                outcome.duration_ms.unwrap_or_default(),
            );
            event.session_id = Some(entry.session_id);
            event.base_target_sha = Some(base.clone());
            event.head_commit_sha = Some(candidate.commit.clone());
            event.files_touched_count = i64::try_from(changed.len()).unwrap_or(i64::MAX);
            event.metadata = serde_json::json!({
                "gate_run_id": gate_run_id,
                "queue_entry_id": entry.id,
                "gate": outcome.gate,
                "status": outcome.status.as_str(),
                "cached": outcome.cached,
                "candidate_tree": simulation.tree,
            });
            crate::warn_unrecorded(
                "record submit gate telemetry",
                self.store().record_broker_event(&main_root, event),
            );
        }

        // A gate the host stopped from judging the change is not a verdict on
        // the change. Collapsing it into `Rejected` tells the agent its correct
        // work is broken, which is untrue and teaches agents to stop reading
        // rejections. Measured over 30 days: 34% of all gate failures on this
        // repository were host faults, and 40% of submits failed.
        //
        // The submission is deferred only when *every* gate that did not pass
        // is a host fault the broker observed itself (see
        // `GateRunOutcome::is_host_fault`). A genuine failure anywhere is still a
        // rejection, so a deferral can never hide one. The finding is still
        // printed and recorded in the entry's details -- `Deferred`, not
        // silent success.
        let knowledge_pass = match proof_start {
            Some(start) => knowledge::check(
                self,
                entry.session_id,
                &candidate,
                &gates,
                &gate_outcomes,
                start,
            )?,
            None => true,
        };
        let verdict = match gate_verdict(&gate_outcomes) {
            GateVerdict::Passed if !knowledge_pass => GateVerdict::Failed,
            result => result,
        };
        let deferred = verdict == GateVerdict::Deferred;
        let all_pass = verdict == GateVerdict::Passed;
        let gate_verification = SubmissionGateVerification {
            status: if !knowledge_pass && !deferred {
                SubmissionGateVerificationStatus::Failed
            } else if !gate_configuration_present {
                SubmissionGateVerificationStatus::NoConfiguration
            } else if gate_outcomes.is_empty() {
                SubmissionGateVerificationStatus::NoGatesTriggered
            } else if deferred {
                SubmissionGateVerificationStatus::Deferred
            } else if all_pass {
                SubmissionGateVerificationStatus::Passed
            } else {
                SubmissionGateVerificationStatus::Failed
            },
            configured_gates,
            selected_gates: gate_outcomes.len(),
            executed_gates: gate_outcomes
                .iter()
                .filter(|outcome| !outcome.cached)
                .count(),
            cached_gates: gate_outcomes
                .iter()
                .filter(|outcome| outcome.cached)
                .count(),
        };
        let mut details = serde_json::json!({
            "merge_commit": candidate.commit.as_str(),
            "base": candidate.base.as_str(),
            "gates": gate_outcomes.iter().map(|o| {
                let mut gate = serde_json::json!({
                    "gate": o.gate,
                    "tree_hash": o.tree_hash,
                    "status": o.status,
                    "failure_class": o.failure_class,
                    "cached": o.cached,
                });
                // Only when true, like `GateRunOutcome::host_fault`: these
                // details become the `merge.verified` payload, whose gate
                // fields are frozen (contract_v1), and a verified entry never
                // has a host fault.
                if o.is_host_fault() {
                    gate["host_fault"] = serde_json::Value::Bool(true);
                }
                gate
            }).collect::<Vec<_>>(),
        });
        if !knowledge_pass && !deferred {
            details["knowledge_blocked"] = serde_json::Value::Bool(true);
        }
        if deferred {
            // The explicit marker is what `status` and `finish` read to tell a
            // deferred entry from one still in flight; both are `Submitted`.
            details["deferred"] = serde_json::Value::Bool(true);
            // The host could not judge the change. Leave the entry submitted so
            // a later `submit` -- or the re-simulation that follows another
            // entry's promotion -- runs it again, and say exactly which gate
            // could not run: the next action is to free the resource, not to
            // edit code that has not been shown to be wrong.
            self.store().set_merge_status_with_candidate(
                entry.id,
                MergeStatus::Submitted,
                Some(candidate.tree.as_str()),
                Some(&details.to_string()),
                &candidate,
            )?;
        } else if all_pass {
            self.store().set_merge_status_with_candidate(
                entry.id,
                MergeStatus::Verified,
                Some(candidate.tree.as_str()),
                Some(&details.to_string()),
                &candidate,
            )?;
            clear_action_required(Path::new(&session.worktree_path));
            let verified_entry = self.queue_entry(entry.id)?;
            self.record_review_submission(&verified_entry)?;
            self.stage_distillation(
                &verified_entry,
                &candidate.base,
                &candidate.commit,
                std::env::var("AETHYME_KNOWLEDGE_K5").as_deref() == Ok("1")
                    && !gate_outcomes.is_empty()
                    && gate_outcomes
                        .iter()
                        .all(|run| !run.cached && run.status == crate::GateStatus::Pass),
            )?;
        } else {
            self.store().set_merge_status_with_candidate(
                entry.id,
                MergeStatus::Rejected,
                Some(candidate.tree.as_str()),
                Some(&details.to_string()),
                &candidate,
            )?;
        }

        // Nothing is promoted: the work lands through the session's pull
        // request. Say so on a verified entry, so a verified-but-unmoved result
        // never reads as a silent failure.
        let promotion_config_warning = PromoteConfig::load_with_warning(&self.main_root_path()).1;
        let promotion_suppressed = all_pass.then(|| {
            let reason = "verified; the work lands through the session's pull request, so \
                          nothing was moved locally";
            match promotion_config_warning.as_deref() {
                Some(warning) => format!("{reason}; {warning}"),
                None => reason.to_string(),
            }
        });
        let entry = self.queue_entry(entry.id)?;
        Ok(SubmitOutcome {
            entry,
            submission_plan,
            conflicts: Vec::new(),
            conflict_details: Vec::new(),
            gate_outcomes,
            graph_integrity: Some(graph_integrity),
            gate_verification,
            no_changes: false,
            lease_warnings: Vec::new(),
            verified_against: None,
            queued_batch: None,
            promoted: false,
            promotion_suppressed,
        })
    }
}
