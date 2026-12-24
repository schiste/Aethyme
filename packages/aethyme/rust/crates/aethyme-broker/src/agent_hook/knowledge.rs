//! Repository knowledge given to an agent unasked, at three moments: when it
//! starts a session, when it first touches a governed path, and when a check
//! refuses its work. A prompt only withdraws what no longer holds.
//! Reuse hook delivery acknowledgement. Store digests, never prompt text.
use super::{Broker, PENDING_PEER_VIEWS, Session, save_hook_state};
use aethyme_engine::knowledge_service::context::{self, held::Ask};
use serde_json::{Value, json};
use std::path::Path;
mod agent;
mod branch;
mod delivery;
mod delta;
mod guard;
mod paths;
pub(crate) mod recheck;
pub(crate) mod refusal;
mod render;
mod shown;
pub(crate) mod start;
#[cfg(test)]
mod tests;
pub(crate) mod touch;
mod written;
pub(super) use guard::answers_for_owner;
pub(super) use written::answer;

/// One delivery to one agent about one session.
struct Moment<'a> {
    name: &'static str,
    main: &'a Path,
    session: &'a Session,
    agent: &'a str,
    /// Leave out records whose quoted source has changed.
    current_only: bool,
}

/// Select, compare with what this agent was shown, and render. What was shown
/// is recorded by [`settle`] or the hook, once the text has been written.
fn tell(moment: &Moment<'_>, ask: Ask<'_>) -> Option<String> {
    let mut shown = {
        let _span = crate::phase_telemetry::span("knowledge_state");
        shown::open(moment.main, moment.session.id)?
    };
    let previous = shown.value["agents"][moment.agent].clone();
    let held = previous["held"].as_object();
    let held = held.map(|held| held.keys().cloned().collect::<Vec<_>>());
    drop(aethyme_engine::knowledge_service::evidence::take());
    let (mut view, known) = gather(moment.session, ask, &held.unwrap_or_default());
    if moment.current_only {
        delivery::drop_changed(&mut view);
    }
    let delta = delta::delta(&previous, &view, &known);
    let text = render::render(&delta);
    if text.is_some() {
        let count = match moment.name {
            "start" => "knowledge_start_delivered",
            "touch" => "knowledge_touch_delivered",
            "refusal" => "knowledge_refusal_delivered",
            _ => "knowledge_recheck_delivered",
        };
        crate::phase_telemetry::add(count, std::time::Duration::ZERO);
    }
    delivery::measure(moment.name, &delta, &view, &known, text.as_deref());
    let changed = ["status", "held"].map(|field| delta.state[field] != previous[field]);
    if changed.contains(&true) {
        shown.put(moment.agent, delta.state);
        if text.is_none() {
            shown.save();
        }
    }
    if text.is_some() {
        let saved = (shown.path, shown.value, Some(shown.lock));
        PENDING_PEER_VIEWS.with(|pending| pending.borrow_mut().push(saved));
    }
    text
}

fn gather(session: &Session, ask: Ask<'_>, held: &[String]) -> (Value, Value) {
    let root = Path::new(&session.worktree_path);
    let on_branch = {
        let _span = crate::phase_telemetry::span("knowledge_branch");
        branch::matches(root, &session.branch)
    };
    if !on_branch {
        return (
            json!({"status":"branch_changed","untrusted_evidence":[],"safe_to_use_as_answer":false,"bytes":0}),
            json!({}),
        );
    }
    let _span = crate::phase_telemetry::span("knowledge_catalogue");
    drop(aethyme_engine::phase_spans::take());
    let collected = context::held::collect(root, ask, held);
    for (name, elapsed) in aethyme_engine::phase_spans::take() {
        crate::phase_telemetry::add(name, elapsed);
    }
    collected
}

/// End a broker command that may have shown knowledge: record it as shown only
/// when the output was written.
pub(crate) fn settle(written: bool) {
    if PENDING_PEER_VIEWS.with(|pending| pending.borrow().is_empty()) {
        return;
    }
    if std::env::var("AETHYME_KNOWLEDGE_M0").as_deref() == Ok("1") {
        crate::phase_telemetry::attach("knowledge_delivery", json!({"written":written}));
    }
    if written {
        super::acknowledge_peer_views();
    } else {
        PENDING_PEER_VIEWS.with(|pending| pending.borrow_mut().clear());
    }
}
