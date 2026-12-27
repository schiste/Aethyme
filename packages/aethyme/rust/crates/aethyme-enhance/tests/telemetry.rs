//! The signals, suggestions and next action drawn from the experience log.

mod support;

use aethyme_enhance::pyjson::Value;
use aethyme_enhance::telemetry::{
    append_event, build_status_artifact, detailed_report, render_status_markdown,
    TELEMETRY_LOG_PATH,
};
use support::Scratch;

fn event(repo: &Scratch, event_type: &str, payload: &[(&str, Value)]) {
    let mut object = Value::object();
    for (key, value) in payload {
        object.set(key, value.clone());
    }
    append_event(repo.path(), event_type, object).unwrap();
}

fn codes(report: &Value, key: &str) -> Vec<String> {
    report
        .get("kpis")
        .and_then(|kpis| kpis.get(key))
        .and_then(Value::as_array)
        .unwrap()
        .iter()
        .map(|item| item.get("code").unwrap().py_str())
        .collect()
}

fn next_command(repo: &Scratch) -> String {
    let status = build_status_artifact(repo.path()).unwrap();
    status
        .get("recommended_next_action")
        .and_then(|action| action.get("command"))
        .unwrap()
        .py_str()
}

#[test]
fn an_unused_deployment_asks_for_a_wrapper_run() {
    let repo = Scratch::new("unused");
    event(&repo, "enhance.deploy", &[]);
    let report = detailed_report(repo.path()).unwrap();
    assert_eq!(codes(&report, "signals"), ["enhanced_but_no_wrapper_usage"]);
    assert_eq!(
        codes(&report, "suggestions"),
        ["load_onboarding_and_use_wrapper"]
    );
    assert_eq!(
        next_command(&repo),
        "aethyme repo experience-telemetry <repo>"
    );
}

#[test]
fn artifact_problems_are_signalled_in_order_of_urgency() {
    let repo = Scratch::new("problems");
    event(
        &repo,
        "repo.compile-skills",
        &[
            (
                "onboarding",
                Value::Object(vec![("commands".into(), Value::Int(1))]),
            ),
            (
                "act",
                Value::Object(vec![("has_fast_test".into(), Value::Bool(false))]),
            ),
        ],
    );
    let report = detailed_report(repo.path()).unwrap();
    assert_eq!(codes(&report, "signals"), ["no_fast_test_detected"]);
    assert_eq!(
        next_command(&repo),
        "aethyme repo init-onboarding-overrides <repo>"
    );

    event(
        &repo,
        "repo.compile-skills",
        &[(
            "onboarding",
            Value::Object(vec![
                ("override_invalid".into(), Value::Bool(true)),
                ("overrides_applied".into(), Value::Bool(true)),
            ]),
        )],
    );
    let report = detailed_report(repo.path()).unwrap();
    let signals = codes(&report, "signals");
    assert!(
        signals.contains(&"invalid_override_present".to_string()),
        "{signals:?}"
    );
    assert!(
        signals.contains(&"maintainer_overrides_active".to_string()),
        "{signals:?}"
    );
    let suggestions = codes(&report, "suggestions");
    assert!(suggestions.contains(&"fix_or_reinitialize_override".to_string()));
    assert!(suggestions.contains(&"review_override_drift".to_string()));
    assert_eq!(
        next_command(&repo),
        "aethyme repo validate-onboarding-overrides <repo>"
    );
    let markdown = render_status_markdown(&build_status_artifact(repo.path()).unwrap()).unwrap();
    assert!(markdown.contains("invalid_override_present"), "{markdown}");
}

#[test]
fn a_healthy_repository_is_told_to_explore() {
    let repo = Scratch::new("healthy");
    assert!(next_command(&repo).starts_with("aethyme explore"));
}

#[test]
fn lines_that_are_not_events_are_counted_apart() {
    let repo = Scratch::new("invalid");
    repo.write(TELEMETRY_LOG_PATH, "\nnot json\n{}\nnot json either\n");
    let report = detailed_report(repo.path()).unwrap();
    assert_eq!(report.get("event_count").unwrap().py_str(), "3");
    let by_type = report.get("by_type").unwrap();
    assert_eq!(by_type.get("invalid_json").unwrap().py_str(), "2");
}

#[test]
fn an_unreadable_log_is_an_error() {
    let repo = Scratch::new("unreadable");
    repo.write(&format!("{TELEMETRY_LOG_PATH}/inside"), "");
    assert!(detailed_report(repo.path())
        .unwrap_err()
        .contains("experience-telemetry"));
}
