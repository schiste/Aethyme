//! Why `broker start` reuses a session.

use super::*;

/// Why `broker start` reused a session instead of creating one.
pub(in super::super) struct AutoReuse {
    pub(super) candidate: crate::StartReuseCandidate,
    /// The command that forces a new session for the same task.
    pub(super) force_new: String,
}

impl AutoReuse {
    pub(super) fn why(&self) -> String {
        self.candidate.describe()
    }

    pub(super) fn json(&self, dirty_paths: &[String], restore_status: &str) -> serde_json::Value {
        serde_json::json!({
            "dirty_paths": dirty_paths,
            "restore_status": restore_status,
            "reused": true,
            "session_id": self.candidate.session_id,
            "reason": self.candidate.reason.as_str(),
            "pull_request": self.candidate.pull_request,
            "owner": self.candidate.owner,
            "parked": self.candidate.parked,
            "why": self.why(),
            "force_new": self.force_new,
        })
    }
}

/// The reuse decision for a `start`, from the caller's identity and the
/// existing sessions.
pub(super) fn plan_start_reuse(
    broker: &mut Broker,
    task: &str,
    agent_identity: Option<&str>,
    tab_flag: Option<&String>,
) -> crate::StartReusePlan {
    use crate::session_holder::{AGENT_PID_ENV, Caller, ProcessTable, caller_in};
    let table = ProcessTable::snapshot();
    let caller = match &table {
        Some(table) => caller_in(table, std::env::var(AGENT_PID_ENV).ok().as_deref()),
        None => Caller::Unidentified,
    };
    let tab_name = session_context_value(
        tab_flag,
        &["AETHYME_SESSION_TAB_NAME", "AETHYME_CHAU7_TAB_NAME"],
    );
    broker.plan_start_reuse(&crate::StartReuseRequest {
        task,
        pull_request: None,
        agent_identity,
        tab_name: tab_name.as_deref(),
        caller: &caller,
        table: table.as_ref(),
    })
}

/// The suggestion a start prints when it created a session although
/// existing ones of the caller match the same work.
pub(super) fn reuse_suggestion_json(
    plan: &crate::StartReusePlan,
    forced_new: bool,
) -> serde_json::Value {
    serde_json::json!({
        "reused": false,
        "forced_new": forced_new,
        "duplicate_candidates": plan.duplicate_candidates,
        "reason": plan.suggestion_reason,
        "suggestions": plan.suggestions,
    })
}
