//! Replaying a submission plan onto its base.

use super::*;

impl Broker {
    pub(crate) fn replay_submission_plan(
        &self,
        plan: &SubmissionPlan,
    ) -> Result<SubmissionReplay, BrokerOpError> {
        if !plan.safe {
            let mut reason = if plan.warnings.is_empty() {
                "commit provenance is ambiguous".into()
            } else {
                plan.warnings.join("; ")
            };
            if plan
                .warnings
                .iter()
                .any(|warning| warning.starts_with("accepted session checkpoint "))
                && let Some(recorded_baseline) = plan.recorded_baseline.as_deref()
            {
                let recovery_branch = format!(
                    "aethyme/recovery/session-{}-{}",
                    plan.session_id,
                    plan.session_head.get(..12).unwrap_or(&plan.session_head)
                );
                reason.push_str(&format!(
                    "\nSafe recovery:\n\
                       1. Review `aethyme broker advanced checkpoint plan --session {}` and apply its exact digest if the plan is safe.\n\
                       2. If automatic recovery refuses an amended promoted commit, preserve it first:\n\
                          git branch {recovery_branch} {}\n\
                          git reset --hard {recorded_baseline}\n\
                          git diff --binary {recorded_baseline} {recovery_branch} | git apply --index\n\
                          git commit\n\
                          aethyme broker submit --session {}\n\
                     Never reset before creating the preservation branch.",
                    plan.session_id, plan.session_head, plan.session_id
                ));
            }
            return Err(BrokerOpError::UnsafeSubmissionPlan {
                session_id: plan.session_id,
                reason,
            });
        }

        let repo = self.repo_handle();
        if self.can_preserve_owned_merge_history(plan)? {
            return Ok(SubmissionReplay {
                history_parent: Some(plan.session_head.clone()),
                tree: repo.commit_tree_id(&plan.session_head)?,
                conflicts: Vec::new(),
                conflict_details: Vec::new(),
            });
        }
        let covering = self.covering_sync_merge(plan)?;
        let mut current = plan.integration_head.clone();
        let mut plain_history = None;
        for commit in &plan.commits {
            if commit.ownership != SubmissionCommitOwnership::SessionOwned
                || commit.integration_state != SubmissionIntegrationState::Pending
            {
                continue;
            }
            // The covering sync merge's tree already carries this commit's
            // work, merged with the integration content it synced.
            if let Some(cover) = &covering
                && cover.merge != commit.commit
                && cover.session_side.contains(&commit.commit)
            {
                continue;
            }
            // When this owned linear commit is already on the exact replay
            // tip, applying its delta produces its existing tree. The replay
            // tip is private: only the final tree and the original provenance
            // reach candidate minting.
            if let [parent] = commit.parents.as_slice()
                && *parent == current
                && *plain_history
                    .get_or_insert_with(|| repo.has_complete_unmodified_history().unwrap_or(false))
            {
                current.clone_from(&commit.commit);
                crate::phase_telemetry::add(
                    "submit_replay_exact_parent",
                    std::time::Duration::ZERO,
                );
                continue;
            }
            // A sync merge can be replayed when the other parent is already
            // present in the captured integration history: as its
            // first-parent delta, or from that parent when it covers its
            // session side (see `covering_sync_merge`). Both retain
            // merge-resolution edits without importing an unaccepted side
            // branch. Other merge shapes remain refused.
            let replayable_sync = commit.parents.len() == 2
                && repo.has_complete_unmodified_history()?
                && repo.is_ancestor_checked(&commit.parents[1], &plan.integration_head)?;
            if commit.parents.len() != 1 && !replayable_sync {
                let short_commit = commit.commit.get(..12).unwrap_or(&commit.commit);
                return Err(BrokerOpError::UnsupportedSubmissionCommit {
                    session_id: plan.session_id,
                    commit: commit.commit.clone(),
                    parent_count: commit.parents.len(),
                    recorded_baseline: plan
                        .recorded_baseline
                        .clone()
                        .unwrap_or_else(|| "<missing>".into()),
                    session_head: plan.session_head.clone(),
                    recovery_branch: format!(
                        "aethyme/recovery/session-{}-{short_commit}",
                        plan.session_id
                    ),
                });
            }
            // A covering sync merge is replayed against the integration
            // commit it merged: its delta from there is exactly the session's
            // work and merge resolutions, and integration edits made since
            // are already in `current`. Any other commit replays its
            // first-parent delta.
            let replay_base = match &covering {
                Some(cover) if cover.merge == commit.commit => {
                    crate::phase_telemetry::add(
                        "submission_replay_sync_merge_three_way",
                        std::time::Duration::ZERO,
                    );
                    &cover.integration_parent
                }
                _ => &commit.parents[0],
            };
            let simulation = repo.merge_tree_with_base(replay_base, &current, &commit.commit)?;
            if !simulation.conflicts.is_empty() {
                let mut history = self.integration_commits_touching_paths(
                    replay_base,
                    &plan.integration_head,
                    &simulation.conflicts,
                );
                // Rebasing flattens the session's sync merges, so each
                // pre-sync commit would replay against later integration
                // edits again. A conflict in a covering sync merge is
                // resolved by merging the integration head instead.
                let covering_merge = covering
                    .as_ref()
                    .is_some_and(|cover| cover.merge == commit.commit);
                let conflict_details = simulation
                    .conflicts
                    .iter()
                    .map(|path| SubmissionConflict {
                        path: path.clone(),
                        originating_commit: commit.commit.clone(),
                        ownership: commit.ownership,
                        integration_side_commits: history.remove(path).unwrap_or_default(),
                        remediation: if covering_merge {
                            format!(
                                "merge integration {} into session {}, resolve {}, commit the merge, then resubmit",
                                plan.integration_head, plan.session_id, path
                            )
                        } else {
                            format!(
                                "rebase session {} onto integration {}, resolve {} while replaying {}, then resubmit",
                                plan.session_id, plan.integration_head, path, commit.commit
                            )
                        },
                        commands: vec![
                            format!("git fetch . {}", plan.integration_head),
                            if covering_merge {
                                format!("git merge {}", plan.integration_head)
                            } else {
                                format!("git rebase {}", plan.integration_head)
                            },
                            format!("aethyme broker submit --session {}", plan.session_id),
                        ],
                    })
                    .collect();
                return Ok(SubmissionReplay {
                    history_parent: None,
                    tree: simulation.tree,
                    conflicts: simulation.conflicts,
                    conflict_details,
                });
            }
            current = repo.commit_tree(
                &simulation.tree,
                &[&current],
                &format!(
                    "chore(broker): replay {} for session {}",
                    &commit.commit[..12],
                    plan.session_id
                ),
                &crate::attribution::Attribution::broker_only(),
            )?;
        }
        Ok(SubmissionReplay {
            history_parent: None,
            tree: repo.commit_tree_id(&current)?,
            conflicts: Vec::new(),
            conflict_details: Vec::new(),
        })
    }
}

/// The commits in `commits` that have a parent, in order: a root commit has
/// no first-parent diff, and so no patch id.
pub(super) fn with_parent(
    commits: &[String],
    shapes: &BTreeMap<String, crate::git::CommitShape>,
) -> Vec<String> {
    commits
        .iter()
        .filter(|commit| {
            shapes
                .get(*commit)
                .is_some_and(|shape| !shape.parents.is_empty())
        })
        .cloned()
        .collect()
}
