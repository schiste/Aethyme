use super::*;

fn view(rows: &[&str]) -> Value {
    json!({"status":"verify_revision","revision":"a","untrusted_evidence":rows.iter().map(|title|json!({"title":title})).collect::<Vec<_>>()})
}

#[test]
fn repeat_suppression_and_fresh_session_delivery() {
    let original = view(&["secret"]);
    let (state, changed) = delta(&Value::Null, &mut original.clone(), false);
    assert!(changed);
    assert!(!state.to_string().contains("secret"));
    let mut repeated = original.clone();
    assert!(!delta(&state, &mut repeated, false).1);
    assert_eq!(repeated["bytes"], 0);
    let mut resumed = original;
    assert!(delta(&state, &mut resumed, true).1);
    assert_eq!(resumed["mode"], "replace");
    assert_eq!(resumed["untrusted_evidence"][0]["title"], "secret");
}

#[test]
fn append_only_new_rows_and_replay_on_revision_or_withdrawal() {
    let (state, _) = delta(&Value::Null, &mut view(&["kept"]), true);
    let mut more = view(&["kept", "new"]);
    let (more_state, changed) = delta(&state, &mut more, false);
    assert!(changed);
    assert_eq!(more["mode"], "append");
    assert_eq!(more["untrusted_evidence"], json!([{"title":"new"}]));
    assert_eq!(more["bytes"], json!({"title":"new"}).to_string().len());
    for mut reordered in [view(&["new", "kept"]), view(&["first", "kept", "new"])] {
        let expected = reordered["untrusted_evidence"].clone();
        assert!(delta(&more_state, &mut reordered, false).1);
        assert_eq!(reordered["mode"], "replace");
        assert_eq!(reordered["untrusted_evidence"], expected);
    }
    let mut reduced = view(&["kept"]);
    assert!(delta(&more_state, &mut reduced, false).1);
    assert_eq!(reduced["mode"], "replace");
    assert_eq!(reduced["untrusted_evidence"][0]["title"], "kept");
    let mut newer = view(&["kept"]);
    newer["revision"] = json!("b");
    assert!(delta(&state, &mut newer, false).1);
    assert_eq!(newer["untrusted_evidence"][0]["title"], "kept");
}

#[test]
fn nothing_found_is_silent_unless_it_withdraws_evidence() {
    let empty = json!({"status":"missing","revision":"a","untrusted_evidence":[],"omitted":2});
    let (state, changed) = delta(&Value::Null, &mut empty.clone(), true);
    assert!(!changed);
    assert!(!delta(&state, &mut empty.clone(), true).1);
    let mut found = view(&["new"]);
    assert!(delta(&state, &mut found, false).1);
    let (shown, _) = delta(&Value::Null, &mut view(&["old"]), true);
    assert!(delta(&shown, &mut empty.clone(), false).1);
    // A failure is still reported, because it is not the same as no evidence.
    let mut failed = json!({"status":"unavailable","untrusted_evidence":[]});
    assert!(delta(&Value::Null, &mut failed, true).1);
}

#[test]
fn stale_branch_withdraws_all_prior_context() {
    let (state, _) = delta(&Value::Null, &mut view(&["old"]), true);
    for status in ["branch_changed", "missing", "unavailable"] {
        let mut now = json!({"status":status,"untrusted_evidence":[]});
        assert!(delta(&state, &mut now, false).1);
        assert_eq!(now["mode"], "replace");
        assert_eq!(now["untrusted_evidence"], json!([]));
    }
}
