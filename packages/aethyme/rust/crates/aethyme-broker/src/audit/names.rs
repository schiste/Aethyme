//! Names of stages and outcomes, and new events.

use super::*;

impl BrokerStage {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::WorkspaceCreate => "workspace_create",
            Self::AgentExec => "agent_exec",
            Self::RebaseSync => "rebase_sync",
            Self::ConflictDetected => "conflict_detected",
            Self::ConflictResolved => "conflict_resolved",
            Self::GateRun => "gate_run",
            Self::TrainAssemble => "train_assemble",
            Self::TrainBisect => "train_bisect",
            Self::PrPush => "pr_push",
        }
    }
}

impl BrokerOutcome {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Conflict => "conflict",
            Self::GateFailed => "gate_failed",
            Self::Bisected => "bisected",
            Self::Timeout => "timeout",
            Self::Error => "error",
        }
    }
}

impl NewBrokerEvent {
    pub fn new(stage: BrokerStage, outcome: BrokerOutcome, duration_ms: i64) -> Self {
        Self {
            trace_id: None,
            session_id: None,
            train_id: None,
            jj_change_id: None,
            stage,
            outcome,
            duration_ms: duration_ms.max(0),
            base_target_sha: None,
            head_commit_sha: None,
            files_touched_count: 0,
            conflicted_files: Vec::new(),
            metadata: Value::Object(Default::default()),
        }
    }
}
