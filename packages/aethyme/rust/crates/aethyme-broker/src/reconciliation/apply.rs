//! Inspecting an upstream ref and applying the reconcile.

use super::*;

impl Broker {
    /// Inspect a previously fetched upstream ref and, when `apply` is set,
    /// atomically replace the integration layer plus its durable queue
    /// description. Ambiguity and content conflicts are reportable plans,
    /// never partial mutations.
    pub fn reconcile_integration(
        &mut self,
        options: IntegrationReconcileOptions,
    ) -> Result<IntegrationReconcileReport, BrokerOpError> {
        self.recover_prepared_reconciliation()?;
        let upstream_head = self
            .repo_handle()
            .resolve_ref(&options.upstream)
            .ok_or_else(|| BrokerOpError::UpstreamRefNotFound {
                upstream: options.upstream.clone(),
            })?;
        let local_main = self.repo_handle().head_commit()?;
        let (branch, old_integration) = self.integration_head()?;
        let queue = self.store().merge_queue()?;
        let plan = build_reconciliation_plan(
            self.repo_handle(),
            &queue,
            &upstream_head,
            &old_integration,
        )?;
        let operator_resolutions =
            load_operator_resolutions(&options, &upstream_head, &old_integration)?;
        let mut report = IntegrationReconcileReport {
            branch: branch.clone(),
            upstream_ref: options.upstream.clone(),
            local_main: local_main.clone(),
            upstream_head: upstream_head.clone(),
            old_integration: old_integration.clone(),
            new_integration: upstream_head.clone(),
            safe: true,
            applied: false,
            plan,
            plan_digest: None,
            entries: Vec::new(),
            resolution_file: operator_resolutions
                .as_ref()
                .map(|loaded| loaded.path.clone()),
            resolution_template: None,
            warnings: Vec::new(),
            next_action: String::new(),
        };

        if !self.repo_handle().is_ancestor(&local_main, &upstream_head) {
            let checkout =
                CheckoutHead::describe(self.repo_handle(), &options.upstream, &local_main);
            // Local main *ahead* of upstream is not divergence: it is what an
            // operator gets by pulling upstream into main. When integration
            // contains upstream too, there is nothing to reconcile, and
            // rebuilding onto upstream would only discard that merge (#405).
            let upstream_in_main = self.repo_handle().is_ancestor(&upstream_head, &local_main);
            if upstream_in_main
                && self
                    .repo_handle()
                    .is_ancestor(&upstream_head, &old_integration)
            {
                report.new_integration = old_integration.clone();
                report.next_action = format!(
                    "nothing to reconcile: {} {upstream_head} is already contained in {} and {branch}; no refs or broker rows were changed",
                    options.upstream, checkout.name
                );
                return Ok(report);
            }
            report.safe = false;
            if upstream_in_main {
                report.warnings.push(format!(
                    "{} already contains {} {upstream_head}, but {branch} {old_integration} does not; refusing to rebuild integration behind {}",
                    checkout.label, options.upstream, checkout.name
                ));
                report.next_action = match &checkout.switch_hint {
                    Some(hint) => hint.clone(),
                    None => format!(
                        "inspect how local main absorbed {} outside {branch}; no refs or broker rows were changed",
                        options.upstream
                    ),
                };
            } else {
                report.warnings.push(format!(
                    "{} is not an ancestor of {} {upstream_head}; refusing to choose between divergent histories",
                    checkout.label, options.upstream
                ));
                report.next_action = checkout.switch_hint.clone().unwrap_or_else(|| {
                    "inspect the main/upstream divergence, update the local main checkout, then rerun the dry-run"
                        .into()
                });
            }
            return Ok(report);
        }

        let missing_unrecorded = validate_unrecorded_resolutions(
            self.repo_handle(),
            self.main_root(),
            &upstream_remote(&options.upstream),
            operator_resolutions.as_ref(),
            &mut report.plan,
            &upstream_head,
        )?;
        let unrecorded_count = report
            .plan
            .commits
            .iter()
            .filter(|commit| {
                commit.origin == IntegrationReconcileCommitOrigin::UnrecordedIntegrationCommit
            })
            .count();
        if !missing_unrecorded.is_empty() {
            report.warnings.push(format!(
                "integration contains unrecorded work in {unrecorded_count} commit(s); every SHA requires an explicit reviewed disposition, missing: {}",
                missing_unrecorded.join(", ")
            ));
        } else if unrecorded_count > 0 {
            report.warnings.push(format!(
                "validated reviewed dispositions for {unrecorded_count} unrecorded integration commit(s)"
            ));
        }

        // Every commit in the local pending layer must be explained by the
        // promoted queue. Otherwise rebuilding from only known entries could
        // silently discard an operator-created or partially recorded commit.
        // Once upstream is already an ancestor of integration, it is the
        // trusted boundary. Local main may intentionally remain behind after
        // a fetch, and upstream commits below this boundary are not pending
        // integration work. Sort by first-parent position because queue IDs
        // can be re-promoted out of order after older conflicts are retried.
        let CandidateLayer {
            candidates,
            integration_layer,
            described_chain_is_complete,
        } = build_candidate_layer(
            self.repo_handle(),
            &queue,
            &report.plan.common_base,
            &report
                .plan
                .commits
                .iter()
                .filter(|commit| {
                    commit.origin == IntegrationReconcileCommitOrigin::UnrecordedIntegrationCommit
                })
                .map(|commit| commit.commit.clone())
                .collect::<Vec<_>>(),
            &old_integration,
        )?;
        if !described_chain_is_complete {
            report.safe = false;
            report.warnings.push(
                "integration contains commits that are not a contiguous promoted queue layer; refusing to rebuild because unrecorded work could be lost"
                    .into(),
            );
            report.next_action =
                "inspect integration history and broker queue records; no refs or broker rows were changed"
                    .into();
            return Ok(report);
        }

        if let Some(loaded) = operator_resolutions.as_ref() {
            validate_resolution_candidates(loaded, &candidates)?;
        }

        let mut classified =
            classify_automatic_entries(self.repo_handle(), &candidates, &upstream_head)?;

        // Explicit operator attestations are evaluated only after every
        // conclusive automatic matcher. They cannot replace machine-derived
        // evidence, and they run before replay so one resolved conflict can
        // unblock classification of every later queue entry.
        if let Some(loaded) = operator_resolutions.as_ref() {
            for (index, candidate) in candidates.iter().enumerate() {
                let Some(resolution) = loaded.resolutions.get(&candidate.entry.id) else {
                    continue;
                };
                if let Some(automatic) = classified[index].as_ref()
                    && matches!(
                        automatic.classification,
                        IntegrationReconcileClassification::AlreadyLanded
                            | IntegrationReconcileClassification::SupersededUpstream
                    )
                {
                    return Err(invalid_resolution(
                        &loaded.path,
                        format!(
                            "queue entry {} is already classified automatically as {}; remove its redundant operator resolution",
                            candidate.entry.id,
                            automatic.classification.as_str()
                        ),
                    ));
                }
                let audit = IntegrationReconcileResolutionAudit {
                    operator: loaded.operator.clone(),
                    reason: resolution.reason.trim().to_string(),
                    resolution_file: loaded.path.clone(),
                    upstream_commit: upstream_head.clone(),
                    old_integration: old_integration.clone(),
                };
                let mut entry = entry_report(
                    candidate,
                    IntegrationReconcileClassification::SupersededUpstream,
                    Some(upstream_head.clone()),
                    None,
                    Vec::new(),
                    format!(
                        "operator {} attested that this promotion is superseded upstream: {}",
                        loaded.operator,
                        resolution.reason.trim()
                    ),
                );
                entry.operator_resolution = Some(audit);
                classified[index] = Some(entry);
            }
        }

        let candidates_by_commit: BTreeMap<String, usize> = candidates
            .iter()
            .enumerate()
            .map(|(index, candidate)| (candidate.merge_commit.clone(), index))
            .collect();
        let unrecorded_by_commit: BTreeMap<String, usize> = report
            .plan
            .commits
            .iter()
            .enumerate()
            .filter(|(_, commit)| {
                commit.origin == IntegrationReconcileCommitOrigin::UnrecordedIntegrationCommit
            })
            .map(|(index, commit)| (commit.commit.clone(), index))
            .collect();
        let mut rebuilt = upstream_head.clone();
        let mut replay_blocked = false;
        let mut replay_safe = true;
        for integration_commit in &integration_layer {
            if let Some(index) = candidates_by_commit.get(integration_commit).copied() {
                let candidate = &candidates[index];
                if let Some(existing) = classified[index].as_ref() {
                    if matches!(
                        existing.classification,
                        IntegrationReconcileClassification::Ambiguous
                            | IntegrationReconcileClassification::GenuinelyConflicting
                    ) {
                        replay_blocked = true;
                        replay_safe = false;
                    }
                    continue;
                }
                if candidate.files.is_empty() || replay_blocked {
                    classified[index] = Some(entry_report(
                        candidate,
                        IntegrationReconcileClassification::Ambiguous,
                        None,
                        None,
                        Vec::new(),
                        if replay_blocked {
                            "cannot classify safely after an earlier unresolved replay".into()
                        } else {
                            "promotion has no changed-path evidence".into()
                        },
                    ));
                    replay_blocked = true;
                    replay_safe = false;
                    continue;
                }
                let simulation = self.repo_handle().merge_tree_with_base(
                    &candidate.old_parent,
                    &rebuilt,
                    &candidate.merge_commit,
                )?;
                if !simulation.conflicts.is_empty() {
                    classified[index] = Some(entry_report(
                        candidate,
                        IntegrationReconcileClassification::GenuinelyConflicting,
                        None,
                        None,
                        simulation.conflicts,
                        "promoted delta conflicts when replayed onto current upstream".into(),
                    ));
                    replay_blocked = true;
                    replay_safe = false;
                    continue;
                }
                if simulation.tree == self.repo_handle().commit_tree_id(&rebuilt)? {
                    classified[index] = Some(entry_report(
                        candidate,
                        IntegrationReconcileClassification::SupersededUpstream,
                        Some(rebuilt.clone()),
                        None,
                        Vec::new(),
                        "promoted delta is content-empty when replayed onto current upstream"
                            .into(),
                    ));
                    continue;
                }
                let replayed = self.repo_handle().commit_tree(
                    &simulation.tree,
                    &[&rebuilt],
                    &format!(
                        "chore(broker): reconcile pending queue entry {} (session {})",
                        candidate.entry.id, candidate.entry.session_id
                    ),
                    &crate::attribution::Attribution::broker_only(),
                )?;
                rebuilt = replayed.clone();
                classified[index] = Some(entry_report(
                    candidate,
                    IntegrationReconcileClassification::StillPending,
                    None,
                    Some(replayed),
                    Vec::new(),
                    "promoted delta is absent upstream and replays cleanly".into(),
                ));
                continue;
            }

            let Some(plan_index) = unrecorded_by_commit.get(integration_commit).copied() else {
                continue;
            };
            let planned = &mut report.plan.commits[plan_index];
            let Some(resolution) = planned.unrecorded_resolution.as_ref().cloned() else {
                planned.execution_evidence =
                    Some("operator disposition is required before replay can be simulated".into());
                replay_blocked = true;
                replay_safe = false;
                continue;
            };
            if replay_blocked {
                planned.execution_evidence =
                    Some("cannot execute after an earlier unresolved replay".into());
                replay_safe = false;
                continue;
            }
            match resolution.disposition {
                IntegrationReconcileUnrecordedDisposition::PreserveAndReplay => {
                    let old_parent = planned
                        .parents
                        .first()
                        .expect("non-root integration commit");
                    let simulation = self.repo_handle().merge_tree_with_base(
                        old_parent,
                        &rebuilt,
                        &planned.commit,
                    )?;
                    if !simulation.conflicts.is_empty() {
                        planned.conflicts = simulation.conflicts;
                        planned.execution_evidence = Some(
                            "reviewed unrecorded delta conflicts when replayed onto current upstream"
                                .into(),
                        );
                        replay_blocked = true;
                        replay_safe = false;
                        continue;
                    }
                    let replayed = self.repo_handle().commit_tree(
                        &simulation.tree,
                        &[&rebuilt],
                        &format!(
                            "chore(broker): preserve unrecorded integration commit {}",
                            planned.commit
                        ),
                        &crate::attribution::Attribution::broker_only(),
                    )?;
                    rebuilt = replayed.clone();
                    planned.replayed_commit = Some(replayed);
                    planned.execution_evidence =
                        Some("reviewed unrecorded delta replays cleanly".into());
                }
                IntegrationReconcileUnrecordedDisposition::ReplacedByExactUpstreamSha => {
                    planned.execution_evidence = Some(format!(
                        "operator selected exact upstream replacement {}",
                        resolution.upstream_commit.as_deref().unwrap_or_default()
                    ));
                }
                IntegrationReconcileUnrecordedDisposition::DropBecauseContentEmpty => {
                    planned.execution_evidence =
                        Some("operator reviewed this commit as content-empty".into());
                }
                IntegrationReconcileUnrecordedDisposition::TrackedElsewhere => {
                    planned.execution_evidence =
                        resolution.tracked_elsewhere.as_ref().map(|tracked| {
                            let pull_request = tracked
                                .pull_request
                                .map(|number| format!(" (pull request #{number})"))
                                .unwrap_or_default();
                            format!(
                                "preserved on {}/{} at {}{pull_request} by {} {}; not replayed",
                                tracked.remote,
                                tracked.branch,
                                tracked.remote_commit,
                                tracked.containment,
                                tracked.matching_commit
                            )
                        });
                }
            }
        }

        report.entries = classified.into_iter().flatten().collect();
        report.safe = replay_safe
            && report.entries.iter().all(|entry| {
                !matches!(
                    entry.classification,
                    IntegrationReconcileClassification::Ambiguous
                        | IntegrationReconcileClassification::GenuinelyConflicting
                )
            });
        report.new_integration = rebuilt;
        report.resolution_template = build_resolution_template(
            &options,
            &upstream_head,
            &old_integration,
            operator_resolutions.as_ref(),
            &report.plan,
            &report.entries,
        );

        if !missing_unrecorded.is_empty() {
            report.safe = false;
            report.next_action = format!(
                "review the complete schema_version 2 resolution_template, optionally write it with `aethyme broker advanced integration reconcile --upstream {} --write-resolution-template <path> --dry-run`, fill every null judgment and reason, then rerun with --resolution-file <path>; no refs or broker rows were changed",
                options.upstream
            );
            return Ok(report);
        }
        report.plan_digest = Some(reconciliation_plan_digest(&report)?);

        if !report.safe {
            report.next_action = if report.resolution_file.is_some() {
                "the resolution file does not cover every ambiguous/conflicting entry; update the attestation and rerun the dry-run; no refs or broker rows were changed".into()
            } else {
                "automatic evidence is insufficient; review the blocked entries and use a commit-bound --resolution-file to attest only work that upstream supersedes; no refs or broker rows were changed".into()
            };
            return Ok(report);
        }
        if !options.apply {
            let digest = report.plan_digest.as_deref().unwrap_or_default();
            report.next_action = if report.resolution_file.is_some() {
                format!(
                    "review this dry-run and its operator attestations, then rerun the same command with --apply --confirm {digest}"
                )
            } else {
                format!(
                    "review this dry-run, then run `aethyme broker advanced integration reconcile --upstream {} --apply --confirm {digest}`",
                    options.upstream,
                )
            };
            return Ok(report);
        }

        let expected = report.plan_digest.clone().unwrap_or_default();
        let Some(confirm) = options.confirm.as_deref() else {
            return Err(BrokerOpError::ReconciliationConfirmationRequired { expected });
        };
        if confirm.len() != 64 || !confirm.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(BrokerOpError::ReconciliationConfirmationNotSha256);
        }
        if confirm != expected {
            return Err(BrokerOpError::ReconciliationConfirmationMismatch {
                actual: confirm.to_string(),
            });
        }

        let updates = reconciliation_updates(&branch, &options.upstream, &report.entries);
        self.store().prepare_integration_reconciliation(
            &branch,
            &options.upstream,
            &local_main,
            &old_integration,
            &upstream_head,
            &report.new_integration,
            report.plan_digest.as_deref().unwrap_or_default(),
            &updates,
        )?;
        let ref_written_by_us = match self.repo_handle().update_branch_ref_checked(
            &branch,
            &report.new_integration,
            &old_integration,
        ) {
            Ok(()) => true,
            Err(ref_error) => {
                // The prepared journal already binds the exact plan and queue
                // updates. As in crash recovery, an exact desired tip permits
                // finalization; any other concurrent target still refuses.
                if self.repo_handle().resolve_ref(&branch).as_deref()
                    != Some(report.new_integration.as_str())
                {
                    self.store().abort_integration_reconciliation()?;
                    return Err(ref_error.into());
                }
                false
            }
        };
        if let Err(store_error) = self.store().finalize_integration_reconciliation() {
            if !ref_written_by_us {
                // Another writer installed this tip. Leave its ref and our
                // prepared journal intact for the existing recovery path;
                // rolling back would undo an advance we did not perform.
                return Err(store_error.into());
            }
            if let Err(rollback_error) = self.repo_handle().update_branch_ref_checked(
                &branch,
                &old_integration,
                &report.new_integration,
            ) {
                return Err(BrokerOpError::ReconciliationRollbackFailed {
                    reason: format!(
                        "database error: {store_error}; ref rollback error: {rollback_error}"
                    ),
                });
            }
            self.store().abort_integration_reconciliation()?;
            return Err(store_error.into());
        }
        crate::warn_unrecorded(
            "refresh the advisory projection",
            self.refresh_advisory_projection(),
        );
        report.applied = true;
        report.next_action =
            "integration and broker queue reconciled; submit new session work normally".into();
        Ok(report)
    }
}
