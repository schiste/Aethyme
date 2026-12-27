//! What `broker advance` reports, and how it stops early.

use super::*;

#[derive(Serialize)]
pub(super) struct Advance {
    pub(super) schema: &'static str,
    pub(super) session_id: i64,
    pub(super) preparation: Option<PreparationState>,
    pub(super) pushed_head: Option<String>,
    pub(super) pull_request: Option<crate::SessionPullRequest>,
    pub(super) state: &'static str,
    pub(super) stage: &'static str,
    pub(super) reason: String,
    pub(super) next_action: String,
    pub(super) operation_id: Option<i64>,
    pub(super) review_status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) preverification: Option<&'static str>,
    #[serde(skip)]
    pub(super) code: u8,
}

impl Advance {
    pub(super) fn new(session_id: i64) -> Self {
        Self {
            schema: "aethyme.broker-advance/v1",
            session_id,
            preparation: None,
            pushed_head: None,
            pull_request: None,
            state: "ready",
            stage: "state",
            reason: String::new(),
            next_action: format!("aethyme broker status --session {session_id}"),
            operation_id: None,
            review_status: None,
            preverification: None,
            code: exit::SUCCESS,
        }
    }

    pub(super) fn stop(&mut self, code: u8, reason: impl Into<String>, next: String) {
        self.state = match code {
            exit::OUTCOME_UNKNOWN => "outcome_unknown",
            exit::REFUSED => "blocked",
            _ => "failed",
        };
        self.code = code;
        self.reason = reason.into();
        self.next_action = next;
    }

    pub(super) fn error(&mut self, error: BrokerOpError) {
        let id = self.session_id;
        let diagnostic = match self.stage {
            "prepare" => format!("aethyme broker submit prepare status --session {id} --json"),
            "publish" => format!("aethyme broker push --session {id} --plan --json"),
            _ => format!("aethyme broker status --session {id} --json"),
        };
        let mut code = exit::for_broker_error(&error);
        let operation_id = match &error {
            BrokerOpError::CoordinatedOperationBlocked { operation_id, .. }
            | BrokerOpError::CoordinatedOperationTimedOut { operation_id, .. } => {
                code = exit::OUTCOME_UNKNOWN;
                Some(*operation_id)
            }
            BrokerOpError::PrePushHookTimedOut { operation_id, .. } => Some(*operation_id),
            _ => None,
        };
        let diagnostic = if let Some(operation_id) = operation_id {
            self.operation_id = Some(operation_id);
            format!("aethyme broker advanced operations list --session {id} --json")
        } else {
            diagnostic
        };
        self.stop(code, error.to_string(), diagnostic);
    }
}
