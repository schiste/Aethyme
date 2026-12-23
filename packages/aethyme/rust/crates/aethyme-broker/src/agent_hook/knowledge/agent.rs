//! Which agent is being told. Claude and Codex both send `session_id` with a
//! hook event, and `agent_id` as well when the event comes from a subagent. A
//! command only sees the conversation in its environment, so what a subagent's
//! command shows counts for its parent. Only a digest is kept.
use serde_json::Value;
use sha2::{Digest, Sha256};

/// An agent whose surface names no conversation.
pub(super) const UNIDENTIFIED: &str = "unidentified";

pub(super) fn from_event(event: &Value) -> String {
    let field = |name: &str| event[name].as_str().unwrap_or_default();
    key(field("session_id"), field("agent_id"))
}

pub(super) fn from_environment() -> String {
    let conversation = ["CODEX_THREAD_ID", "CLAUDE_CODE_SESSION_ID"]
        .into_iter()
        .find_map(|name| std::env::var(name).ok().filter(|value| !value.is_empty()));
    key(&conversation.unwrap_or_default(), "")
}

fn key(conversation: &str, subagent: &str) -> String {
    if conversation.is_empty() && subagent.is_empty() {
        return UNIDENTIFIED.to_owned();
    }
    let digest = Sha256::digest(format!("{conversation}\n{subagent}").as_bytes());
    format!("{digest:x}")[..16].to_owned()
}

#[test]
fn a_subagent_is_not_its_parent() {
    let event = |id: &str, agent: Option<&str>| {
        from_event(&serde_json::json!({"session_id":id,"agent_id":agent}))
    };
    assert_eq!(event("a", None), event("a", None));
    assert_ne!(event("a", None), event("a", Some("1")));
    assert_ne!(event("a", Some("1")), event("a", Some("2")));
    assert_eq!(from_event(&serde_json::json!({})), UNIDENTIFIED);
}
