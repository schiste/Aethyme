//! Building the submission plan of a session head.

use super::*;

impl Broker {
    pub(crate) fn build_submission_plan(
        &self,
        session: &crate::types::Session,
        session_head: &str,
        integration_head: &str,
    ) -> Result<SubmissionPlan, BrokerOpError> {
        let repo = self.repo_handle();
        let crate::submission_ownership::OwnershipCheckpoint {
            accepted: accepted_checkpoint,
            repaired: repaired_checkpoint,
            selected: selected_checkpoint,
        } = crate::submission_ownership::OwnershipCheckpoint::select(repo, session, session_head);
        let Some(recorded_baseline) = selected_checkpoint else {
            return Ok(SubmissionPlan {
                session_id: session.id,
                recorded_baseline: None,
                session_head: session_head.to_string(),
                integration_head: integration_head.to_string(),
                safe: false,
                commits: Vec::new(),
                merged_tree_paths: Vec::new(),
                warnings: vec![
                    "session has no recorded baseline; commit ownership is ambiguous".into(),
                ],
            });
        };

        let mut warnings = Vec::new();
        if let (Some(accepted), Some(repaired)) = (accepted_checkpoint, repaired_checkpoint) {
            warnings.push(format!(
                "accepted session checkpoint {accepted} was rewritten by broker repair; ownership resumes from the broker-recorded repair baseline {repaired}"
            ));
        }
        // Reuse the exact exclusive walk when it is needed for both inherited
        // ownership and the later ancestry membership check. This cache is
        // local to this plan and these captured head OIDs; a later plan build
        // performs its own walk. Keep the ownership use strict (`?`) and the
        // later-only use best-effort with its existing ancestry fallback.
        let mut outside_integration: Option<BTreeSet<String>> = None;
        let (owned, inherited) = if repo.is_ancestor(recorded_baseline, session_head) {
            let owned = repo.commits_between_oldest(recorded_baseline, session_head)?;
            let inherited = if accepted_checkpoint.is_some() {
                // The checkpoint and everything before it already passed
                // promotion. A replayed integration commit commonly has a
                // different SHA, so ancestry alone must not reintroduce that
                // proven contribution as inherited work.
                Vec::new()
            } else {
                let owned_set = owned.iter().cloned().collect::<BTreeSet<_>>();
                let outside = repo.commits_excluding_oldest(session_head, integration_head)?;
                outside_integration = Some(outside.iter().cloned().collect());
                outside
                    .into_iter()
                    .filter(|commit| !owned_set.contains(commit))
                    .collect::<Vec<_>>()
            };
            (owned, inherited)
        } else if accepted_checkpoint.is_some() {
            return Ok(SubmissionPlan {
                session_id: session.id,
                recorded_baseline: Some(recorded_baseline.to_string()),
                session_head: session_head.to_string(),
                integration_head: integration_head.to_string(),
                safe: false,
                commits: repo
                    .commits_excluding_oldest(session_head, integration_head)?
                    .into_iter()
                    .map(|commit| {
                        let parents = repo.commit_parents(&commit)?;
                        Ok(SubmissionCommitProvenance {
                            commit,
                            parents,
                            ownership: SubmissionCommitOwnership::Ambiguous,
                            integration_state: SubmissionIntegrationState::Ambiguous,
                            patch_id: None,
                            matching_integration_commits: Vec::new(),
                        })
                    })
                    .collect::<Result<Vec<_>, BrokerOpError>>()?,
                merged_tree_paths: Vec::new(),
                warnings: vec![format!(
                    "accepted session checkpoint {recorded_baseline} is not an ancestor of session HEAD {session_head}; follow-up ownership must remain {recorded_baseline}..{session_head}, so integration HEAD {integration_head} cannot replace it as the ownership boundary"
                )],
            });
        } else if repo.is_ancestor(integration_head, session_head) {
            warnings.push(format!(
                "recorded baseline {recorded_baseline} was rewritten; ownership uses the unambiguous rebased range {integration_head}..{session_head}"
            ));
            (
                repo.commits_between_oldest(integration_head, session_head)?,
                Vec::new(),
            )
        } else {
            return Ok(SubmissionPlan {
                session_id: session.id,
                recorded_baseline: Some(recorded_baseline.to_string()),
                session_head: session_head.to_string(),
                integration_head: integration_head.to_string(),
                safe: false,
                commits: repo
                    .commits_excluding_oldest(session_head, integration_head)?
                    .into_iter()
                    .map(|commit| {
                        let parents = repo.commit_parents(&commit)?;
                        Ok(SubmissionCommitProvenance {
                            commit,
                            parents,
                            ownership: SubmissionCommitOwnership::Ambiguous,
                            integration_state: SubmissionIntegrationState::Ambiguous,
                            patch_id: None,
                            matching_integration_commits: Vec::new(),
                        })
                    })
                    .collect::<Result<Vec<_>, BrokerOpError>>()?,
                merged_tree_paths: Vec::new(),
                warnings: vec![format!(
                    "recorded baseline {recorded_baseline} is not an ancestor of session HEAD {session_head}; commit ownership is ambiguous"
                )],
            });
        };

        // Every question below is asked of the whole commit list at once:
        // asking it once per commit spawned several git processes each, and
        // a session cut from a main far ahead of integration carries every
        // commit of that drift, so submit grew to 45 minutes (#463).
        let ordered = inherited
            .into_iter()
            .map(|commit| {
                (
                    commit,
                    SubmissionCommitOwnership::InheritedFromRecordedBaseline,
                )
            })
            .chain(
                owned
                    .into_iter()
                    .map(|commit| (commit, SubmissionCommitOwnership::SessionOwned)),
            )
            .collect::<Vec<_>>();
        let names = ordered
            .iter()
            .map(|(commit, _)| commit.clone())
            .collect::<Vec<_>>();
        let shapes = repo.commit_shapes(&names)?;
        let patch_ids = repo.first_parent_patch_ids(&with_parent(&names, &shapes))?;

        // Integration patch identities can affect provenance only for a
        // session commit that has a patch identity. Root and empty-diff
        // commits have none, so avoid walking and hashing integration history
        // when the session has no patch identities to compare. Ancestry and
        // exact-merge classification below still runs for every session.
        let mut integration_by_patch: BTreeMap<String, Vec<String>> = BTreeMap::new();
        if !patch_ids.is_empty() {
            let integration_candidates =
                repo.first_parent_commits_excluding_oldest(integration_head, recorded_baseline)?;
            // The session batch commonly already contains commits shared with
            // integration. Reuse their exact object-identity results so an
            // overlapping first-parent history is not diffed twice. Keep
            // scanning every integration candidate absent from the session
            // batch: patch-equivalent commits still populate the public match
            // list even when ancestry already proves a session commit is integrated.
            let unseen_candidates = integration_candidates
                .iter()
                .filter(|commit| !shapes.contains_key(*commit))
                .cloned()
                .collect::<Vec<_>>();
            let candidate_shapes = repo.commit_shapes(&unseen_candidates)?;
            let candidate_patch_ids =
                repo.first_parent_patch_ids(&with_parent(&unseen_candidates, &candidate_shapes))?;
            for commit in integration_candidates {
                if let Some(patch_id) = patch_ids
                    .get(&commit)
                    .or_else(|| candidate_patch_ids.get(&commit))
                {
                    integration_by_patch
                        .entry(patch_id.clone())
                        .or_default()
                        .push(commit);
                }
            }
        }

        // Each commit here, and each parent of one, is reachable from the
        // session HEAD, so it is an ancestor of integration exactly when it
        // is not among the commits the session HEAD has and integration
        // lacks. One rev-list answers that for all of them; if it cannot run,
        // ask per commit as before.
        let outside_integration = outside_integration.or_else(|| {
            repo.commits_excluding_oldest(session_head, integration_head)
                .ok()
                .map(|commits| commits.into_iter().collect::<BTreeSet<_>>())
        });
        let reaches_integration = |commit: &str| match &outside_integration {
            Some(outside) => !outside.contains(commit),
            None => repo.is_ancestor(commit, integration_head),
        };
        let synced_second_parents = shapes
            .values()
            .filter(|shape| shape.parents.len() == 2 && reaches_integration(&shape.parents[1]))
            .map(|shape| shape.parents[1].clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        let second_parent_shapes = repo.commit_shapes(&synced_second_parents)?;

        let mut commits = Vec::with_capacity(ordered.len());
        for (commit, ownership) in ordered {
            let shape = &shapes[&commit];
            let parents = shape.parents.clone();
            let patch_id = patch_ids.get(&commit).cloned();
            let matching_integration_commits = patch_id
                .as_ref()
                .and_then(|patch| integration_by_patch.get(patch))
                .cloned()
                .unwrap_or_default();
            let exact_integration_sync = parents.len() == 2
                && second_parent_shapes
                    .get(&parents[1])
                    .is_some_and(|second| second.tree == shape.tree);
            let integration_state = if reaches_integration(&commit) || exact_integration_sync {
                SubmissionIntegrationState::AlreadyIntegratedByAncestry
            } else {
                match matching_integration_commits.len() {
                    0 => SubmissionIntegrationState::Pending,
                    1 => SubmissionIntegrationState::AlreadyIntegratedByStablePatchIdentity,
                    _ => SubmissionIntegrationState::Ambiguous,
                }
            };
            commits.push(SubmissionCommitProvenance {
                commit,
                parents,
                ownership,
                integration_state,
                patch_id,
                matching_integration_commits,
            });
        }

        let ambiguous = commits.iter().any(|commit| {
            commit.ownership == SubmissionCommitOwnership::Ambiguous
                || commit.integration_state == SubmissionIntegrationState::Ambiguous
        });
        if ambiguous {
            warnings.push(
                "one or more commits have ambiguous provenance; normalized replay must refuse this plan"
                    .into(),
            );
        }
        Ok(SubmissionPlan {
            session_id: session.id,
            recorded_baseline: Some(recorded_baseline.to_string()),
            session_head: session_head.to_string(),
            integration_head: integration_head.to_string(),
            safe: !ambiguous,
            commits,
            merged_tree_paths: Vec::new(),
            warnings,
        })
    }
}
