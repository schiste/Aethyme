//! The most recent onboarding and act events.

use super::*;

pub(in crate::telemetry) fn latest_onboarding_payload(latest_payloads: &Value) -> Value {
    for event_type in ["enhance.verify", "enhance.deploy", "repo.compile-skills"] {
        let payload = match latest_payloads.get(event_type) {
            Some(v) if v.truthy() => v.clone(),
            _ => Value::object(),
        };
        if let Some(onboarding @ Value::Object(_)) = payload.get("onboarding") {
            return onboarding.clone();
        }
    }
    Value::object()
}

pub(in crate::telemetry) fn latest_act_payload(latest_payloads: &Value) -> Value {
    for event_type in ["enhance.verify", "enhance.deploy", "repo.compile-skills"] {
        let payload = match latest_payloads.get(event_type) {
            Some(v) if v.truthy() => v.clone(),
            _ => Value::object(),
        };
        if let Some(act @ Value::Object(_)) = payload.get("act") {
            return act.clone();
        }
    }
    Value::object()
}
