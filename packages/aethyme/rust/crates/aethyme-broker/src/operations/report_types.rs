//! Coordinated commands and their reports.

use super::*;

#[derive(Debug, Clone)]
pub struct CoordinatedCommand {
    pub session_id: i64,
    pub provider: OperationProvider,
    /// Required for GitHub operations and remote Git operations. `owner/repo`.
    pub repository: Option<String>,
    /// Broker-resolved identity for an internal remote Git workflow. This is
    /// distinct from the caller's `--repo owner/name` assertion.
    pub resolved_target: Option<crate::ResolvedRemoteTarget>,
    /// Optional audit label. The coordination lock is derived independently
    /// from the command arguments and cannot be narrowed by this value.
    pub scope: Option<String>,
    pub declared_effect: Option<OperationEffect>,
    pub destructive_confirmed: bool,
    /// The live session whose branch a destructive write may delete or
    /// rewrite (`--cross-session`). Without it such a write is refused (#393).
    pub cross_session: Option<i64>,
    /// `--ref-write-acknowledged`: the operator confirmed that a gh command
    /// whose branch the broker cannot determine touches no other live
    /// session's branch. Requires `--destructive` (#393).
    pub ref_write_acknowledged: bool,
    /// Required for writes; identifies the user request or documented workflow.
    pub authorization_reason: Option<String>,
    pub args: Vec<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct CoordinatedOperationReport {
    pub operation: CoordinatedOperation,
    pub classification: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolved_target: Option<crate::ResolvedRemoteTarget>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub github_target: Option<crate::ResolvedGithubTarget>,
    pub command_success: bool,
    pub stdout: String,
    pub stderr: String,
    /// True when the command wrote more stdout than the broker retained.
    pub stdout_truncated: bool,
    /// True when the command wrote more stderr than the broker retained.
    pub stderr_truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub post_merge_cleanup: Option<PostMergeCleanupReport>,
    /// Exactly what a successful push sent. Empty for anything that was not a
    /// plannable push.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pushed_refs: Vec<PushedRef>,
    /// Set when a successful merge was observed to carry this session's work
    /// onto the default branch, so the session can finish without resubmitting.
    pub representing_commit: Option<String>,
    /// Pull request this operation created, when it created one. Recorded so
    /// the session that opened it can be told about review activity without a
    /// human first noticing the number (#150). The watch is *not* started
    /// here: doing so would poll the provider while this operation still holds
    /// the repository write lock, which is the head-of-line stall of #138.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_pull_request: Option<i64>,
    /// Set when the child finished and its outcome is journaled, but the
    /// broker database stayed busy past the retry budget. `operation` then
    /// carries the child's true outcome in memory; the next broker command
    /// records it from the journal (see `operations::outcome_journal`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outcome_record_pending: Option<PendingOutcomeRecord>,
    /// Set when the database already held a different outcome than the one
    /// this run's child produced. `operation` carries the observed outcome;
    /// the database row was left as it was and the journal kept as
    /// `*.conflict` for review.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outcome_conflict: Option<OutcomeConflict>,
    /// The remote's default branch, read in the same `ls-remote` as a push's
    /// pre-push evidence when the caller asked for it. `None` when it was not
    /// asked for or could not be read unambiguously.
    #[serde(skip)]
    pub(crate) remote_default_observation: Option<RemoteDefaultObservation>,
}

/// The remote default branch as one under-lock push read saw it.
///
/// It is read from the push endpoint, so it stands for what a fetch would
/// bring only when the fetch endpoint is the same; `broker push` checks that
/// before asking for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RemoteDefaultObservation {
    /// The ref on the remote, e.g. `refs/heads/main`.
    pub(crate) remote_ref: String,
    /// What the remote held; `None` when it had no such ref.
    pub(crate) oid: Option<String>,
    /// When the read started, in epoch milliseconds: the remote held `oid`
    /// at some moment after this.
    pub(crate) read_started_at_ms: i64,
}

impl CoordinatedOperationReport {
    pub fn ok(&self) -> bool {
        self.operation.status == OperationStatus::Succeeded
    }

    /// What external inspection concluded about a create that exited non-zero.
    ///
    /// The ambiguity #184 reports is "did it create the issue or not", and by
    /// the time this is rendered the journal already holds the answer. Saying
    /// it out loud is the difference between having an answer and having a
    /// record of one. `None` where there is nothing to say: a command that
    /// creates nothing, or an outcome still unknown -- which
    /// [`Self::unknown_outcome_recovery`] reports far more loudly.
    pub fn create_outcome(&self) -> Option<String> {
        let details: serde_json::Value =
            serde_json::from_str(self.operation.details_json.as_deref()?).ok()?;
        let evidence = details.get("create_reconciliation")?.get("evidence")?;
        match evidence.get("classification")?.as_str()? {
            "succeeded" => Some(
                match evidence.get("created").and_then(serde_json::Value::as_str) {
                    Some(created) => {
                        format!("the command failed, but it had already created {created}")
                    }
                    None => "the command failed, but it had already created the resource".into(),
                },
            ),
            "failed" => {
                Some("the command failed and the repository shows nothing was created".into())
            }
            _ => None,
        }
    }

    pub fn unknown_outcome_recovery(&self) -> Option<UnknownOutcomeRecovery> {
        (self.operation.status == OperationStatus::OutcomeUnknown)
            .then(|| UnknownOutcomeRecovery::from_operation(&self.operation))
    }
}
