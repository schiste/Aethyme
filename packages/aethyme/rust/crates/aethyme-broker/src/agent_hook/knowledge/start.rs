//! Session start: at most three matching records, once per agent, whether they
//! arrive in `broker start` output or through the start hook.
use super::*;

/// For `broker start`, adopt and scope declaration output.
pub(crate) fn command(
    broker: &Broker,
    session_id: i64,
    declared: &[String],
    task: Option<&str>,
) -> Option<Value> {
    let main = broker.main_root();
    if !paths::confirm(main) {
        return None;
    }
    let _span = crate::phase_telemetry::span("knowledge_start");
    let session = broker.store_ref().session(session_id).ok()?;
    paths::index(main, session.id, Path::new(&session.worktree_path))?;
    let agent = agent::from_environment();
    if agent == agent::UNIDENTIFIED {
        // Nothing says this is the caller that ran the last command.
        shown::forget(main, &agent);
    }
    let words = format!("{} {}", declared.join(" "), task.unwrap_or_default());
    let moment = Moment {
        name: "start",
        main,
        session: &session,
        agent: &agent,
        current_only: false,
    };
    let text = tell(&moment, Ask::Words(&words))?;
    Some(json!({"untrusted":true,"text":text}))
}

/// An agent whose context was cleared or compacted has been shown nothing.
/// Also when its directory names no session, as in the main checkout.
pub(crate) fn reset(broker: &Broker, event: &Value) {
    let agent = agent::from_event(event);
    let source = event["source"].as_str().unwrap_or("startup");
    let lost =
        matches!(source, "clear" | "compact") || agent == agent::UNIDENTIFIED && source != "resume";
    if lost && paths::on(broker.main_root()) {
        shown::forget(broker.main_root(), &agent);
    }
}

/// For the start hook. `session` is the checkout's own or, in the main
/// checkout, the one this agent holds. An agent that already read the start in
/// the command's output, or resumes, only learns what no longer holds.
pub(crate) fn hook(broker: &Broker, session: &Session, event: &Value) -> Option<String> {
    let main = broker.main_root();
    if session.status.is_closed() || event["cancelled"] == true || !paths::confirm(main) {
        return None;
    }
    let _span = crate::phase_telemetry::span("knowledge_start");
    paths::index(main, session.id, Path::new(&session.worktree_path))?;
    let agent = agent::from_event(event);
    let told = !shown::open(main, session.id)?.value["agents"][&agent].is_null();
    let words = delivery::start_words(broker, session);
    let ask = if told {
        Ask::Records(&[])
    } else {
        Ask::Words(&words)
    };
    let moment = Moment {
        name: "start",
        main,
        session,
        agent: &agent,
        current_only: false,
    };
    tell(&moment, ask)
}
