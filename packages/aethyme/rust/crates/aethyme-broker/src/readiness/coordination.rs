//! The coordination and agent context dimensions.

use super::*;

pub(super) fn coordination_dimension(state: &BrokerStateInspection) -> ReadinessDimension {
    match state {
        BrokerStateInspection::Missing => dimension_with(
            ReadinessDimensionId::Coordination,
            ReadinessState::Limited,
            "broker state is absent; no sessions have been coordinated yet",
            vec![evidence(
                "broker-state",
                "readiness did not create missing broker state",
            )],
            vec![action(
                "Create the first isolated session when work begins",
                Some("aethyme broker start --task \"<task>\" --short-name \"<short name>\""),
            )],
        ),
        BrokerStateInspection::Ready { live_sessions, .. } => dimension_with(
            ReadinessDimensionId::Coordination,
            ReadinessState::Ready,
            "broker storage is readable and healthy",
            vec![evidence(
                "live-sessions",
                format!("{live_sessions} live session(s) observed without refreshing them"),
            )],
            Vec::new(),
        ),
        BrokerStateInspection::Invalid(reason) => dimension_with(
            ReadinessDimensionId::Coordination,
            ReadinessState::NotReady,
            "broker state is invalid",
            vec![evidence("broker-state", reason.clone())],
            vec![action(
                "Inspect broker recovery options",
                Some("aethyme broker status doctor"),
            )],
        ),
        BrokerStateInspection::Inaccessible(reason) => dimension_with(
            ReadinessDimensionId::Coordination,
            ReadinessState::Unknown,
            "broker state could not be inspected without mutation",
            vec![evidence("broker-state", reason.clone())],
            vec![action(
                "Grant read access and rerun readiness",
                Some("aethyme broker status readiness"),
            )],
        ),
    }
}

pub(super) fn agent_context_dimension(
    facts: &CertificationFacts,
    root: &Path,
) -> ReadinessDimension {
    let protocol = check(facts, "certify.agents-protocol");
    let protocol_ready = protocol.is_some_and(|check| check.status == CheckStatus::Pass);
    let onboarding = match aethyme_enhance::onboarding::expected_onboarding_files(root) {
        Ok(expected) => {
            let mut missing = 0;
            let mut stale = 0;
            for (relative, content) in expected {
                match std::fs::read(root.join(relative)) {
                    Ok(actual) if actual == content.as_bytes() => {}
                    Ok(_) => stale += 1,
                    Err(error) if error.kind() == ErrorKind::NotFound => missing += 1,
                    Err(_) => stale += 1,
                }
            }
            if missing > 0 {
                (
                    ReadinessState::NotReady,
                    format!("{missing} onboarding artifact(s) are missing"),
                )
            } else if stale > 0 {
                (
                    ReadinessState::Limited,
                    format!("{stale} onboarding artifact(s) are stale"),
                )
            } else {
                (
                    ReadinessState::Ready,
                    "onboarding artifacts match tracked inputs".into(),
                )
            }
        }
        Err(error) => (
            ReadinessState::Unknown,
            format!("onboarding could not be derived: {error}"),
        ),
    };
    let state = if !protocol_ready {
        ReadinessState::NotReady
    } else {
        onboarding.0
    };
    let mut evidence_items = vec![evidence("onboarding", onboarding.1)];
    if let Some(protocol) = protocol {
        evidence_items.push(evidence(protocol.id, protocol.detail.clone()));
    }
    dimension_with(
        ReadinessDimensionId::AgentContext,
        state,
        match state {
            ReadinessState::Ready => "agent protocol and generated context are current",
            ReadinessState::Limited => "agent context exists but is stale",
            ReadinessState::NotReady => "agent protocol or generated context is missing",
            ReadinessState::Unknown => "agent context could not be fully inspected",
            ReadinessState::NotApplicable => unreachable!(),
        },
        evidence_items,
        if state == ReadinessState::Ready {
            Vec::new()
        } else {
            vec![action(
                "Regenerate agent-facing context after reviewing the deployment",
                Some("aethyme deploy --repo ."),
            )]
        },
    )
}
