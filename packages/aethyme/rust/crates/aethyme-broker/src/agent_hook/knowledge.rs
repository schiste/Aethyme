//! Reuse hook delivery acknowledgement. Store digests, never prompt text.
use super::{Broker, PENDING_PEER_VIEWS, Session, hook_state_path, save_hook_state};
use serde_json::{Value, json};
use std::path::Path;
mod branch;
mod delivery;
mod delta;
mod guard;
mod render;
mod written;
pub(super) use guard::answers_for_owner;
pub(super) use written::answer;
#[cfg(test)]
mod tests;

pub(crate) fn scope(session: &Session, intent: &str) -> Option<Value> {
    let root = Path::new(&session.worktree_path);
    if !aethyme_engine::knowledge_service::context::enabled(root) {
        return None;
    }
    let _span = crate::phase_telemetry::span("knowledge_scope_capture");
    Some(gather(session, intent, &[]).0)
}

fn gather(session: &Session, intent: &str, held: &[String]) -> (Value, Value) {
    let root = Path::new(&session.worktree_path);
    if !branch::matches(root, &session.branch) {
        return (
            json!({"status":"branch_changed","untrusted_evidence":[],"safe_to_use_as_answer":false,"bytes":0}),
            json!({}),
        );
    }
    let ask = aethyme_engine::knowledge_service::context::held::Ask::Words(intent);
    aethyme_engine::knowledge_service::context::held::collect(root, ask, held)
}

pub(super) fn update(
    broker: &Broker,
    session: &Session,
    event: &Value,
    fresh: bool,
) -> Option<String> {
    if !aethyme_engine::knowledge_service::context::enabled(broker.main_root())
        || session.status.is_closed()
        || event["cancelled"] == true
    {
        return None;
    }
    let _span = crate::phase_telemetry::span("knowledge_hook_delta");
    let path = hook_state_path(broker.main_root(), "hook-knowledge", session.id)?;
    std::fs::create_dir_all(path.parent()?).ok()?;
    let file = crate::file_lock::open_lock_file(&path.with_extension("lock")).ok()?;
    let guard = crate::file_lock::ExclusiveFileLock::try_acquire(file).ok()??;
    let previous: Value = std::fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let intent = delivery::intent(broker, session, event);
    let held = previous["held"].as_object();
    let held = held.map(|held| held.keys().cloned().collect::<Vec<_>>());
    drop(aethyme_engine::knowledge_service::evidence::take());
    let (view, known) = gather(session, &intent, &held.unwrap_or_default());
    let delta = delta::delta(&previous, &view, &known, fresh);
    let text = render::render(&delta);
    delivery::measure(&delta, &view, &known, text.as_deref());
    if text.is_none() {
        // Nothing to acknowledge, but a fresh agent has been shown nothing.
        if delta.state != previous {
            save_hook_state(Some(&path), &delta.state);
        }
        return None;
    }
    PENDING_PEER_VIEWS.with(|pending| pending.borrow_mut().push((path, delta.state, Some(guard))));
    text
}
