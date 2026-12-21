use super::*;

#[test]
fn intent_keeps_objective_after_a_long_prompt() {
    let text = terms(&"word ".repeat(100), "review queue limit", || {
        vec!["src/queue.rs".into()]
    });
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

#[test]
fn focused_question_preserves_late_terms_and_avoids_lease_lookup() {
    let prompt =
        "What does the reviewer have to sign before ratifying a public source-backed requirement?";
    assert_eq!(
        terms(prompt, "broader task", || panic!("unneeded query")),
        prompt
    );
    let long = format!("{prompt} {}", "é".repeat(900));
    assert_eq!(terms(&long, "task", Vec::new).chars().count(), 500);
}

#[test]
fn filler_and_repeated_words_keep_scope() {
    assert!(
        terms("What about the rule rule rule", "review queue", || vec![
            "docs/rules.md".into()
        ])
        .contains("review queue")
    );
}
