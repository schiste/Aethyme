mod availability;
mod partitions;
use super::*;

#[test]
fn omissions_are_unknown() {
    let result = aggregate(&[
        Value::Null,
        json!({"duration_ms":100,"knowledge_coverage":{"open":0,"schema_version":1,"duration_ms":100,"expected":4,"observed":2,"secret":"not returned"}}),
    ]);
    assert_eq!(result["samples"], 1);
    assert_eq!(result["unknown"], 1);
    assert_eq!(result["event_coverage"], 0.5);
    assert_eq!(result["coverage"], result["event_coverage"]);
    assert_eq!(result["unknown_ms"], 100);
    assert!(result["wall_time_coverage"].is_null());
    assert!(result["exclusive_wall_ms"].is_null());
    assert!(!result.to_string().contains("secret"));
    assert!(aggregate(&[])["coverage"].is_null());
}

fn metric() -> Value {
    json!({"command":"status","duration_ms":10,"knowledge_coverage":{"open":0,"schema_version":1,"duration_ms":10,"observed":2,"expected":2},
        "latency_attribution":{"schema_version":1,"elapsed_ms":10,"censored_spans":0,"dropped_spans":0,
            "critical_path_intervals":[{"operation":"private"}],"exclusive_wall_ms":{"git":8,"unknown":2}}})
}

#[test]
fn event_gaps_are_independent_of_attribution() {
    let mut row = metric();
    row["knowledge_coverage"]["open"] = json!(1);
    row["knowledge_coverage"]["observed"] = json!(1);
    row["latency_attribution"]["exclusive_wall_ms"] = json!({"git":10,"unknown":0});
    let (result, partial) = comparison(Some(&[row.clone(), row]));
    assert!(partial);
    let w = &result["candidate"];
    assert_eq!(w["wall_time_coverage"], 1.0);
    assert_eq!(w["event_coverage"], 0.5);
    assert_eq!(w["reasons"], json!(["event_gap", "open_events"]));
}
