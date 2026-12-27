//! Repair and checkpoint recovery plans.

use super::*;

/// Result of `broker repair --session`: a conservative recovery action
/// plus the refreshed gate-selection surface.
#[derive(Debug, serde::Serialize)]
pub struct RepairReport {
    pub session_id: i64,
    pub worktree_path: String,
    pub source: RepairSource,
    pub action: RepairAction,
    pub base: Option<String>,
    pub pending_commits: Vec<String>,
    pub submission_plan: crate::SubmissionPlan,
    pub leases_refreshed: bool,
    pub affected_gates: Vec<RepairGateSelection>,
    pub next_command: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SessionCheckpointRecoveryPlan {
    pub session_id: i64,
    pub old_checkpoint: Option<String>,
    pub proposed_checkpoint: Option<String>,
    pub session_head: String,
    pub integration_branch: String,
    pub integration_head: Option<String>,
    pub integration_relation: Option<AdoptIntegrationRelation>,
    pub ahead_commits: u64,
    pub behind_commits: u64,
    pub pending_commits: Vec<String>,
    pub submission_plan: Option<crate::SubmissionPlan>,
    pub preservation_branch: String,
    pub clean_worktree: bool,
    pub safe: bool,
    pub refusals: Vec<String>,
    pub refusal_codes: Vec<CheckpointRefusalCode>,
    pub next_actions: Vec<CheckpointRecoveryAction>,
    pub digest: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckpointRefusalCode {
    DirtyWorktree,
    MissingAcceptedCheckpoint,
    MissingAcceptedCheckpointObject,
    NoReanchorRequired,
    IntegrationNotAncestor,
    MissingAcceptedIntegrationProof,
    AcceptedIntegrationNotContained,
    SubmissionProvenanceUnsafe,
    SubmissionProvenanceUnavailable,
    MissingIntegrationRef,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct CheckpointRecoveryAction {
    pub kind: String,
    pub command: String,
    pub description: String,
    pub mutates_repository: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SessionCheckpointApplyReport {
    pub plan: SessionCheckpointRecoveryPlan,
    pub applied: bool,
    pub accepted_session_head: String,
    pub preservation_ref: String,
}

pub(super) fn record_checkpoint_refusal(
    refusals: &mut Vec<String>,
    refusal_codes: &mut Vec<CheckpointRefusalCode>,
    code: CheckpointRefusalCode,
    message: impl Into<String>,
) {
    refusals.push(message.into());
    refusal_codes.push(code);
}

pub(super) fn finish_checkpoint_recovery_plan(
    mut plan: SessionCheckpointRecoveryPlan,
) -> Result<SessionCheckpointRecoveryPlan, BrokerOpError> {
    if plan.next_actions.is_empty() {
        plan.next_actions = checkpoint_recovery_actions(&plan);
    }
    plan.digest.clear();
    let bytes = serde_json::to_vec(&plan)?;
    plan.digest = format!("{:x}", Sha256::digest(bytes));
    Ok(plan)
}

fn checkpoint_recovery_actions(
    plan: &SessionCheckpointRecoveryPlan,
) -> Vec<CheckpointRecoveryAction> {
    if plan.safe {
        return vec![CheckpointRecoveryAction {
            kind: "apply_reviewed_plan".into(),
            command: format!(
                "aethyme broker advanced checkpoint apply --session {} --confirm <plan-digest>",
                plan.session_id
            ),
            description: "Apply only after reviewing this exact digest-bound plan.".into(),
            mutates_repository: true,
        }];
    }

    let mut actions = vec![CheckpointRecoveryAction {
        kind: "preserve_session_tip".into(),
        command: format!(
            "git branch {} {}",
            plan.preservation_branch, plan.session_head
        ),
        description: "Preserve the complete session tip before any history rewrite.".into(),
        mutates_repository: true,
    }];
    if let Some(integration) = plan.integration_head.as_deref() {
        actions.push(CheckpointRecoveryAction {
            kind: "inspect_divergence".into(),
            command: format!(
                "git log --graph --oneline --decorate --boundary {integration}...{}",
                plan.preservation_branch
            ),
            description:
                "Review both histories; do not blanket-rebase onto integration because it may contain unrelated promoted work."
                    .into(),
            mutates_repository: false,
        });
    }
    actions.push(CheckpointRecoveryAction {
        kind: "start_clean_replay_session".into(),
        command: format!(
                    "aethyme broker start --task \"recover session {} from {}\" --short-name \"Recovery\"",
            plan.session_id, plan.preservation_branch
        ),
        description:
            "Replay only reviewed session-owned commits into the new worktree, then submit normally."
                .into(),
        mutates_repository: true,
    });
    actions
}
