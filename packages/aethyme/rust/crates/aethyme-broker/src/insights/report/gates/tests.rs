use super::*;

#[test]
fn grouping_borrows_each_gate_and_retains_zero_run_names() {
    let gate = |name: &str, status, duration_ms| GateObservation {
        gate_name: name.to_owned(),
        status,
        duration_ms,
        wait_duration_ms: Some(5),
        first_output_ms: None,
        failure_class: None,
    };
    let history = [
        gate("lint", "pass", Some(3)),
        gate("test", "error", None),
        gate("lint", "fail", Some(9)),
    ];
    let groups = by_name(&history);
    let (key, rows) = groups.get_key_value("lint").unwrap();
    assert!(std::ptr::eq(*key, history[0].gate_name.as_str()));
    assert!(std::ptr::eq(rows[0], &history[0]));
    assert!(std::ptr::eq(rows[1], &history[2]));

    let (all, summaries) = summarize(&history);
    assert_eq!(all, summaries["lint"]);
    assert_eq!(all.runs, 2);
    assert_eq!(all.passed, 1);
    assert_eq!(all.execute_ms.mean_ms, Some(6));
    assert_eq!(summaries["test"].runs, 0);
    assert_eq!(summaries["test"].pass_rate, None);
}
