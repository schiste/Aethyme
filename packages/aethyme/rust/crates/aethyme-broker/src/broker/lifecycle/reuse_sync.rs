//! Moving a reused checkout and adopting integration drift.

use super::*;

impl Broker {
    pub(in super::super) fn synchronize_reuse_checkout(
        &mut self,
        checkout: &GitRepo,
        integration_branch: &str,
        integration_head: &str,
        session_branch: &str,
    ) -> Result<AdoptIntegrationSync, BrokerOpError> {
        let integration_ref = format!("refs/heads/{integration_branch}");
        if self.repo.resolve_ref(&integration_ref).as_deref() != Some(integration_head) {
            return Err(reuse_freshness_refusal(format!(
                "configured integration ref {integration_ref} changed during preflight; retry the task handoff"
            )));
        }
        let dirty_paths = checkout.dirty_paths()?;
        if !dirty_paths.is_empty() {
            return Err(BrokerOpError::ReuseSyncDirty { paths: dirty_paths });
        }

        let before_head = checkout.head_commit()?;
        let branch = checkout.current_branch()?;
        let expected_head_ref = format!("refs/heads/{branch}");
        if branch != session_branch
            || checkout.symbolic_ref("HEAD").as_deref() != Some(expected_head_ref.as_str())
        {
            return Err(reuse_freshness_refusal(
                "the session checkout is detached or no longer on its recorded branch",
            ));
        }
        if before_head != integration_head
            && !checkout
                .has_complete_unmodified_history()
                .map_err(|error| {
                    reuse_freshness_refusal(format!(
                        "could not verify the session history before integration synchronization: {error}"
                    ))
                })?
        {
            return Err(reuse_freshness_refusal(
                "the repository has shallow or replaced history, so integration synchronization cannot be verified",
            ));
        }
        let outcome = if before_head == integration_head {
            AdoptIntegrationSyncOutcome::AlreadyCurrent
        } else {
            if !checkout
                .is_ancestor_checked(&before_head, integration_head)
                .map_err(|error| {
                    reuse_freshness_refusal(format!(
                        "could not verify the requested integration fast-forward: {error}"
                    ))
                })?
            {
                let ahead = checkout.commit_count_between(integration_head, &before_head)?;
                let behind = checkout.commit_count_between(&before_head, integration_head)?;
                let relation = match (ahead, behind) {
                    (_, 0) => AdoptIntegrationRelation::Ahead,
                    _ => AdoptIntegrationRelation::Diverged,
                };
                return Err(BrokerOpError::ReuseSyncNotFastForward {
                    session_head: before_head,
                    integration_head: integration_head.to_owned(),
                    relation: relation.as_str(),
                });
            }
            checkout.fast_forward_checkout_from(&branch, &before_head, integration_head)?;
            AdoptIntegrationSyncOutcome::FastForwarded
        };

        let after_head = checkout.head_commit()?;
        if after_head != integration_head {
            return Err(BrokerOpError::ReuseSyncVerification {
                expected: integration_head.to_string(),
                actual: after_head,
            });
        }
        if self.repo.resolve_ref(&integration_ref).as_deref() != Some(integration_head) {
            return Err(reuse_freshness_refusal(format!(
                "configured integration ref {integration_ref} moved during synchronization; inspect the checkout before reuse"
            )));
        }
        Ok(AdoptIntegrationSync {
            outcome,
            integration_branch: integration_branch.to_string(),
            integration_head: integration_head.to_string(),
            before_head,
            after_head,
        })
    }

    /// `may_create_integration` keeps reuse behaviour unchanged while letting a
    /// plain adopt report drift without bringing the integration branch into
    /// existence as a side effect of describing state (issue #144).
    pub(in super::super) fn adopt_integration_drift(
        &mut self,
        checkout: &GitRepo,
        session_id: i64,
        may_create_integration: bool,
    ) -> Result<AdoptIntegrationDrift, BrokerOpError> {
        let _span = crate::phase_telemetry::span("adopt_drift_report");
        let session_head = checkout.head_commit()?;
        // A non-promoting repository compares against its fetched default
        // branch: integration is not maintained there, and the next step for a
        // checkout behind that branch is `sync`, not an integration command.
        let upstream = self.upstream_verification_head();
        let (inspect_drift, inspect_unowned) = if upstream.is_some() {
            (
                format!("aethyme broker sync --session {session_id}"),
                "aethyme broker status".to_string(),
            )
        } else {
            let command = "aethyme broker status".to_string();
            (command.clone(), command)
        };
        let (integration_branch, integration_head) = match upstream {
            Some(head) => head,
            None if may_create_integration => self.integration_head()?,
            None => self.integration_head_snapshot()?,
        };
        if session_head == integration_head {
            return Ok(AdoptIntegrationDrift {
                session_head,
                integration_branch,
                integration_head,
                relation: AdoptIntegrationRelation::Current,
                ahead_commits: 0,
                behind_commits: 0,
                overlapping_changed_paths: Vec::new(),
                warning: None,
                safe_next_action: format!(
                    "continue with session {session_id} on the current integration baseline"
                ),
            });
        }
        let ahead_commits = checkout.commit_count_between(&integration_head, &session_head)?;
        let behind_commits = checkout.commit_count_between(&session_head, &integration_head)?;
        let relation = match (ahead_commits, behind_commits) {
            (0, 0) => AdoptIntegrationRelation::Current,
            (0, _) => AdoptIntegrationRelation::Behind,
            (_, 0) => AdoptIntegrationRelation::Ahead,
            _ => AdoptIntegrationRelation::Diverged,
        };

        let overlapping_changed_paths = checkout
            .merge_base(&session_head, &integration_head)
            .ok()
            .map(|base| -> Result<Vec<String>, BrokerOpError> {
                let session_paths = checkout.changed_files(&base)?;
                let integration_paths = checkout.changed_between(&base, &integration_head)?;
                let mut overlaps = session_paths
                    .into_iter()
                    .filter(|session_path| {
                        integration_paths.iter().any(|integration_path| {
                            crate::leases::paths_overlap(session_path, integration_path)
                        })
                    })
                    .collect::<Vec<_>>();
                overlaps.sort();
                overlaps.dedup();
                Ok(overlaps)
            })
            .transpose()?
            .unwrap_or_default();

        // Only the Ahead guidance consumes submission provenance. Behind and
        // diverged checkouts need a drift warning, not a patch-id scan of the
        // repository's history while adoption holds the lifecycle claim.
        let submittable_owned_commits = if matches!(relation, AdoptIntegrationRelation::Ahead) {
            self.store.session(session_id).map_or(0, |session| {
                self.submittable_owned_commits(&session, &session_head, &integration_head)
            })
        } else {
            0
        };

        let (warning, safe_next_action) = match relation {
            AdoptIntegrationRelation::Current => (
                None,
                format!("continue with session {session_id} on the current integration baseline"),
            ),
            AdoptIntegrationRelation::Behind => (
                Some(format!(
                    "session HEAD is {behind_commits} commit(s) behind {integration_branch}; inspect drift before editing"
                )),
                inspect_drift,
            ),
            AdoptIntegrationRelation::Ahead if submittable_owned_commits > 0 => (
                Some(format!(
                    "session HEAD is {ahead_commits} commit(s) ahead of {integration_branch}; {submittable_owned_commits} pending session-owned commit(s) are safe to submit before starting a follow-up"
                )),
                format!("aethyme broker submit --session {session_id}"),
            ),
            AdoptIntegrationRelation::Ahead => (
                Some(format!(
                    "session HEAD is {ahead_commits} commit(s) ahead of {integration_branch}, but none are session-owned under the recorded baseline, so submit will not replay them; they predate this adoption. To submit them, re-adopt from a base that precedes them"
                )),
                inspect_unowned,
            ),
            AdoptIntegrationRelation::Diverged => (
                Some(format!(
                    "session HEAD and {integration_branch} have diverged ({ahead_commits} ahead, {behind_commits} behind); reconcile before editing"
                )),
                inspect_drift,
            ),
        };

        Ok(AdoptIntegrationDrift {
            session_head,
            integration_branch,
            integration_head,
            relation,
            ahead_commits,
            behind_commits,
            overlapping_changed_paths,
            warning,
            safe_next_action,
        })
    }
}
