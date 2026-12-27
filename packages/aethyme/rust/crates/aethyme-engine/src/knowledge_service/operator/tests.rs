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

#[test]
fn delivery_counts_missing_evidence_and_keeps_known_moments_only() {
    let row = |status: &str, included: u64, moment: &str| {
        let selected = u64::from(status == "verify_revision");
        json!({"knowledge_delivery":{"schema_version":1,"status":status,"mode":"append","written":true,
            "selected":selected,"selected_bytes":selected * 10,"included":u64::from(included > 0),
            "included_bytes":included,"moment":moment}})
    };
    let summary = super::delivery::summary(&[
        row("missing", 0, "start"),
        row("verify_revision", 10, "private words"),
        row("verify_revision", 10, "touch"),
    ]);
    assert_eq!(summary["samples"], 3);
    assert_eq!(summary["without_evidence"], 1);
    assert_eq!(summary["with_evidence_emitted"], 2);
    assert_eq!(
        summary["emitted_by_moment"],
        json!({"start":0,"touch":1,"refusal":0,"recheck":0})
    );
    assert!(!summary.to_string().contains("private"));
}
