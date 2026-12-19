use super::*;

#[test]
fn intent_keeps_objective_after_a_long_prompt() {
    let text = terms(
        &"word ".repeat(100),
        "review queue limit",
        &["src/queue.rs".into()],
    );
    assert!(text.starts_with("src/queue.rs "));
    assert!(text.ends_with("review queue limit"));
    assert!(text.split_whitespace().count() <= 16);
}

#[test]
fn redacted_measurements_are_separate_from_output_success() {
    let state = json!({"rows":["private"]});
    let view = json!({"mode":"private","status":"private","untrusted_evidence":[],"bytes":0,"selected_bytes":10,"omitted":2});
    let x = sample(&state, &view, false);
    assert_eq!(x["mode"], "unchanged");
    assert_eq!(x["status"], "unavailable");
    assert_eq!(x["selected"], 1);
    assert_eq!(x["included"], 0);
    assert!(!x.to_string().contains("private"));
}
