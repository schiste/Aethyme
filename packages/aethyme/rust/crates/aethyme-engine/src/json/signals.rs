//! Blast radius and activation.

use super::*;

pub(super) fn graph_signals(signals: &GraphSignals) -> String {
    format!(
        "{{\"boundary_clarity\":{},\"entrypoint_clarity\":{},\"config_hygiene\":{},\"hidden_coupling\":{},\"parser_visibility\":{}}}",
        signal_assessment(&signals.boundary_clarity),
        signal_assessment(&signals.entrypoint_clarity),
        signal_assessment(&signals.config_hygiene),
        signal_assessment(&signals.hidden_coupling),
        signal_assessment(&signals.parser_visibility),
    )
}

fn signal_assessment(signal: &SignalAssessment) -> String {
    format!(
        "{{\"score\":{},\"level\":{},\"evidence\":{}}}",
        signal.score,
        string(&signal.level),
        string_array(&signal.evidence),
    )
}
