//! Whether a session can be reused.

use super::*;

impl StartReuseCandidate {
    /// Whether a plain `start` may continue this session on its own: the
    /// caller owns it by tab, its holder is proven gone, it is stale or
    /// parked (not merely idle: a live agent may be waiting), and the match
    /// is strong.
    pub(crate) fn reusable(&self) -> bool {
        self.strong
            && self.holder_gone
            && self.owner == Some("tab")
            && (self.parked || self.status == SessionStatus::Stale)
    }

    /// Why this session is the one to continue, in words.
    pub fn describe(&self) -> String {
        let why = match (self.reason, self.pull_request) {
            (DuplicateWorkReason::SameTask, _) => "its task is the same".to_string(),
            (_, Some(pr)) => format!("it works on PR #{pr}"),
            (reason, None) => reason.describe(None),
        };
        let owner = match self.owner {
            Some("holder") => "held by this agent",
            Some("tab") => "from this tab",
            Some(_) => "of the same agent identity",
            None => "owned by someone else",
        };
        format!(
            "{why}, it is {}{}, and it is {owner}",
            self.status.as_str(),
            if self.parked {
                " with a parked checkout"
            } else {
                ""
            }
        )
    }
}

pub(super) fn holder_relation(
    store: &crate::BrokerStore,
    session_id: i64,
    request: &StartReuseRequest<'_>,
) -> HolderRelation {
    let Ok(latest) = store.latest_session_holder_event(session_id) else {
        return HolderRelation::Unknown;
    };
    let Some(event) = latest else {
        return HolderRelation::Unbound;
    };
    let Some(holder) = event
        .payload_json
        .as_deref()
        .and_then(|text| serde_json::from_str::<crate::session_holder::AgentProcess>(text).ok())
    else {
        return HolderRelation::Unknown;
    };
    if matches!(request.caller, crate::session_holder::Caller::Agent(agent) if *agent == holder) {
        return HolderRelation::Caller;
    }
    match request.table {
        Some(table) if table.is_alive(&holder) => HolderRelation::Live,
        Some(_) => HolderRelation::Gone,
        None => HolderRelation::Unknown,
    }
}
