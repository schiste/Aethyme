//! A prompt never brings knowledge. It only withdraws what this agent was
//! shown and what no longer holds.
use super::*;

pub(crate) fn prompt(broker: &Broker, sessions: &[&Session], event: &Value) -> Option<String> {
    let main = broker.main_root();
    if sessions.is_empty() || event["cancelled"] == true || !paths::on(main) {
        return None;
    }
    let agent = agent::from_event(event);
    let told = |session: &Session| {
        let shown = shown::open(main, session.id)?;
        let held = shown.value["agents"][&agent]["held"].as_object()?;
        (!held.is_empty()).then_some(())
    };
    let told = sessions
        .iter()
        .filter(|session| !session.status.is_closed() && told(session).is_some())
        .collect::<Vec<_>>();
    if told.is_empty() || !paths::confirm(main) {
        return None;
    }
    let _span = crate::phase_telemetry::span("knowledge_recheck");
    let texts = told.into_iter().filter_map(|session| {
        let moment = Moment {
            name: "recheck",
            main,
            session,
            agent: &agent,
            current_only: false,
        };
        tell(&moment, Ask::Records(&[]))
    });
    let texts = texts.collect::<Vec<_>>();
    (!texts.is_empty()).then(|| texts.join("\n"))
}
