//! Withdraw answer safety wherever the selected Explore profile exposes it.

use serde_json::Value;

pub(super) fn withdraw(answer: &mut Value) {
    let navigation = answer
        .get("safe_to_use_as_navigation")
        .or_else(|| answer.pointer("/trust_policy/safe_to_use_as_navigation"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    answer["safe_to_use_as_answer"] = false.into();
    if let Some(trust) = answer.get_mut("trust_policy").filter(|v| v.is_object()) {
        trust["safe_to_use_as_answer"] = false.into();
        withdraw_candidate(trust);
    }
    // A compact answer omits some projections. Graph-free search readiness
    // describes coverage rather than the safety of a graph-backed answer.
    for (path, field, fallback) in [
        ("/observability/readiness", "status", "degraded"),
        ("/observability/answer_safety", "mode", "failed"),
    ] {
        let Some(view) = answer.pointer_mut(path).filter(|v| v.is_object()) else {
            continue;
        };
        if view[field] != "answer_safe" && view.get("answer_safe_after_observability").is_none() {
            continue;
        }
        if view[field] == "answer_safe" {
            view[field] = if navigation {
                "navigation_only"
            } else {
                fallback
            }
            .into();
        }
        for key in [
            "fresh_enough",
            "answer_safe_by_evidence",
            "answer_safe_after_observability",
        ] {
            if let Some(value) = view.get_mut(key) {
                *value = false.into();
            }
        }
        if let Some(value) = view.get_mut("navigation_only_after_observability") {
            *value = navigation.into();
        }
        withdraw_candidate(view);
    }
}

fn withdraw_candidate(view: &mut Value) {
    if view["trust_policy"] == "answer_candidate" {
        view["trust_policy"] = "needs_verification".into();
        view["reason"] =
            "This checkout is behind a local reference. Verify against current source.".into();
    }
}
