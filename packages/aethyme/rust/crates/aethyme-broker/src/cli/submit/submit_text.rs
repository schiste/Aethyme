//! The text of a submit.

use super::*;

/// The legacy text rendering of a submit and its exit status.
pub(super) fn render_submit_text(
    broker: &mut crate::Broker,
    outcome: &crate::SubmitOutcome,
) -> Result<(), UsageError> {
    if !outcome.conflicts.is_empty() {
        eprintln!("✗ conflict — rejected before any gate ran. Conflicting files:");
        for conflict in &outcome.conflict_details {
            eprintln!(
                "  - {} from session commit {} ({})",
                conflict.path,
                conflict.originating_commit,
                conflict.ownership.as_str()
            );
            if !conflict.integration_side_commits.is_empty() {
                eprintln!(
                    "    integration side: {}",
                    conflict.integration_side_commits.join(", ")
                );
            }
        }
        eprintln!(
            "Instructions written to the session worktree at {}",
            crate::ACTION_REQUIRED_RELPATH
        );
        eprintln!(
            "Quick start: git fetch . {base} && git rebase {base}   (then resubmit)",
            base = outcome.entry.base_commit
        );
        return Err(UsageError::Exit {
            message: "submission conflicted".into(),
            code: crate::exit_status::REFUSED,
        });
    } else {
        if let Some(graph) = &outcome.graph_integrity
            && graph.enforced
        {
            out!(
                "graph integrity: {:?} (tree {}, policy {}) — {}",
                graph.status,
                short_commit(&graph.tree_hash),
                short_commit(&graph.policy_digest),
                graph.reason
            );
            if !graph.changed_paths.is_empty() {
                out!("  stale graph paths: {}", graph.changed_paths.join(", "));
            }
            if let Some(advice) = graph.advice() {
                out!("  advice: {advice}");
            }
        }
        let gate_wall_ms: i64 = outcome
            .gate_outcomes
            .iter()
            .filter(|gate| !gate.cached)
            .filter_map(|gate| gate.duration_ms)
            .sum();
        for gate in &outcome.gate_outcomes {
            if gate.cached {
                out!(
                    "gate {:<20} {} (cached, tree {}, saved {})",
                    gate.gate,
                    gate_status_label(gate.status, gate.failure_class),
                    short_commit(&gate.tree_hash),
                    duration_label(gate.duration_ms)
                );
            } else {
                out!(
                    "gate {:<20} {} in {} (tree {})",
                    gate.gate,
                    gate_status_label(gate.status, gate.failure_class),
                    duration_label(gate.duration_ms),
                    short_commit(&gate.tree_hash),
                );
            }
            render_gate_failure_tail(gate);
        }
        match outcome.gate_verification.status {
            crate::SubmissionGateVerificationStatus::NotRun => {}
            crate::SubmissionGateVerificationStatus::NoConfiguration => out!(
                "verification: conflict-only — the base has no .aethyme/gates.toml; 0 gates selected"
            ),
            crate::SubmissionGateVerificationStatus::NoGatesTriggered => out!(
                "verification: no gate matched this diff ({} configured, 0 selected); review triggers with `aethyme broker advanced gates affected --session {}`",
                outcome.gate_verification.configured_gates,
                outcome.entry.session_id
            ),
            crate::SubmissionGateVerificationStatus::Passed => out!(
                "verification: {} selected gate(s) passed ({} executed, {} cached)",
                outcome.gate_verification.selected_gates,
                outcome.gate_verification.executed_gates,
                outcome.gate_verification.cached_gates
            ),
            crate::SubmissionGateVerificationStatus::Failed => out!(
                "verification: {} selected gate(s) did not all pass",
                outcome.gate_verification.selected_gates
            ),
            // Deliberately not phrased as a failure. The gate never judged the
            // change, so the next action is to free the host resource and
            // resubmit -- not to edit code that has not been shown to be wrong.
            crate::SubmissionGateVerificationStatus::Deferred => out!(
                "verification: deferred — a selected gate could not run on this host \
                 (resources, disk, or its first timeout); the change was not judged. Free \
                 the resource, then `aethyme broker submit --session {}` again without \
                 changing code",
                outcome.entry.session_id
            ),
        }
        if !outcome.no_changes {
            out!("gate wall time: {}ms", gate_wall_ms);
        }
        if outcome.entry.status.as_str() == "verified"
            && matches!(
                outcome.gate_verification.status,
                crate::SubmissionGateVerificationStatus::NoConfiguration
                    | crate::SubmissionGateVerificationStatus::NoGatesTriggered
            )
        {
            out!(
                "entry {} → conflict-checked (no gate verification)",
                outcome.entry.id
            );
        } else {
            out!(
                "entry {} → {}",
                outcome.entry.id,
                outcome.entry.status.as_str(),
            );
            // A verified entry never moves anything, and reads as a silent
            // failure without the reason (#290 phase 2.2).
            if let Some(reason) = &outcome.promotion_suppressed {
                out!("  {reason}");
            }
        }
        if let Some(base) = &outcome.verified_against {
            if base.source == crate::VERIFIED_AGAINST_UPSTREAM {
                out!(
                    "  verified against {} at {} (verify-only: integration is not used)",
                    base.reference,
                    short_commit(&base.commit)
                );
            }
            if let Some(reason) = &base.fallback_reason {
                eprintln!("⚠ {reason}");
            }
        }
        for warning in &outcome.lease_warnings {
            eprintln!(
                "note: path overlap ({}): {}",
                crate::lease_wording::merge_conflict_risk(warning.severity.as_deref()),
                crate::lease_wording::session_path_overlap(
                    warning.session_id,
                    &warning.path,
                    warning.reason.as_deref()
                )
            );
            if let Some(changes) = &warning.other_changes {
                eprintln!("{}", crate::overlap_diff::render(changes, "  "));
            }
        }
        if outcome.no_changes {
            // "Nothing pending" is the right summary only when nothing was
            // set aside. Commits that predate the recorded baseline are not
            // session-owned, and saying so here is what saves the reader
            // from reading the plan JSON to find out why (issue #144).
            let inherited = outcome
                .submission_plan
                .commits
                .iter()
                .filter(|commit| {
                    commit.ownership
                        == crate::SubmissionCommitOwnership::InheritedFromRecordedBaseline
                })
                .count();
            if inherited > 0 {
                out!(
                    "What now: no pending session-owned content remains to integrate, but \
                     {inherited} commit(s) on this branch predate the recorded baseline{} \
                     and are not session-owned, so they were not replayed. To submit them, \
                     re-adopt the worktree from a base that precedes them.",
                    outcome
                        .submission_plan
                        .recorded_baseline
                        .as_deref()
                        .map(|baseline| format!(" ({})", &baseline[..12.min(baseline.len())]))
                        .unwrap_or_default(),
                );
            } else {
                out!(
                    "What now: no pending session-owned content remains to integrate; \
                     aethyme/integration was not moved and no gates ran."
                );
            }
            return Ok(());
        }
        if outcome.entry.status.as_str() == "rejected"
            || outcome.gate_verification.status == crate::SubmissionGateVerificationStatus::Deferred
        {
            // "Fix forward" only follows a verdict. A deferred change was never
            // judged, so there is nothing yet to fix.
            if outcome.entry.status.as_str() == "rejected"
                && let Ok(info) = broker.store().session(outcome.entry.session_id)
                && std::path::Path::new(&info.worktree_path) == broker.main_root()
            {
                eprintln!(
                    "note: this work is already on main (main-checkout session) — \
                     the broker cannot hold it back. Fix forward on main and resubmit."
                );
            }
            let code = submission_exit_code(outcome);
            return Err(UsageError::Exit {
                message: if code == crate::exit_status::ENVIRONMENT {
                    "gates could not run on this host (resource contention or \
                     environment); the code was not judged. Free the resource and resubmit"
                        .into()
                } else {
                    "gates failed on the merged tree".into()
                },
                code,
            });
        }
        // "What now?" — the next expected human action was
        // implicit (dogfood feedback 2026-07-14).
        // The same guard finish and blockers use: `push --pr` refuses without
        // a fetched default branch or the repository's push opt-in, so name
        // the step that works there instead.
        let session_id = outcome.entry.session_id;
        let has_default = broker.repo_handle().upstream_default().is_some();
        let land = if has_default && crate::session_push::session_push_enabled(broker.repo_handle())
        {
            format!(
                "Land the work through the session's pull request \
                 (`aethyme broker push --session {session_id} --pr`)"
            )
        } else if has_default {
            format!(
                "Session pushes are not enabled here (commit `push_session_branches = true` \
                 under [delivery] in .aethyme/config.toml to allow them): land the work \
                 through a pull request, then prove it landed (`aethyme broker advanced \
                 representation scan --session {session_id}`)"
            )
        } else {
            format!(
                "With no fetched default branch, land the work by merging the session branch \
                 into the local default branch, then prove it landed (`aethyme broker advanced \
                 representation scan --session {session_id}`)"
            )
        };
        out!(
            "What now: entry {} is verified and nothing moved locally. {land}, or finish \
             with `aethyme broker finish --session {session_id}`.",
            outcome.entry.id,
        );
    }
    // `--json` used to exit 0 for a rejected or conflicted entry, so a
    // caller reading only the exit code saw a failed gate as success.
    let code = submission_exit_code(outcome);
    if code != crate::exit_status::SUCCESS {
        return Err(UsageError::SilentExit(code));
    }
    Ok(())
}

/// `broker repair`.
/// `broker push`: publish the session's own branch, optionally with a draft PR.
/// `broker sync`.
/// The one command to run next when the session's preparation is stale
/// because the idle strip or a restore removed its dependencies.
pub(super) fn stripped_next_action(broker: &crate::Broker, session: i64) -> Option<String> {
    crate::preparation::stripped_since_prepared(broker.main_root(), session).then(|| {
        crate::phase_telemetry::add("prepare_next_action_shown", std::time::Duration::ZERO);
        crate::preparation::prepare_command(session)
    })
}
