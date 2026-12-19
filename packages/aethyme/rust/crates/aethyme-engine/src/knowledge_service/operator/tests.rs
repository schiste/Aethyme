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
fn partitions_are_sparse_and_do_not_disclose_dimensions() {
    let mut idle = metric();
    idle["latency_attribution"]["exclusive_wall_ms"] = json!({"unknown":10});
    let result = aggregate(&[metric(), idle, metric()]);
    assert_eq!(result["attribution_samples"], 3);
    assert_eq!(result["exclusive_wall_ms"], json!({"git":16,"unknown":14}));
    assert!(!result.to_string().contains("private"));
}

#[test]
fn reject_invalid_partitions_without_losing_coverage_or_leaking_partial_totals() {
    for (path, value) in [
        ("/latency_attribution/schema_version", json!(2)),
        ("/latency_attribution/elapsed_ms", json!(9)),
        ("/latency_attribution/censored_spans", json!(1)),
        ("/latency_attribution/dropped_spans", Value::Null),
        ("/latency_attribution/dropped_spans", json!(1)),
        (
            "/latency_attribution/exclusive_wall_ms",
            json!({"private":9,"unknown":1}),
        ),
        ("/latency_attribution/exclusive_wall_ms", json!({"git":10})),
        (
            "/latency_attribution/exclusive_wall_ms",
            json!({"git":u64::MAX,"unknown":11}),
        ),
        ("/latency_attribution/exclusive_wall_ms/unknown", json!(1)),
    ] {
        let mut bad = metric();
        *bad.pointer_mut(path).unwrap() = value;
        let result = aggregate(&[metric(), bad]);
        assert_eq!(result["samples"], 2);
        assert_eq!(result["wall_time_coverage"], 0.4);
        assert_eq!(result["unknown_ms"], 12);
        assert_eq!(result["attribution_samples"], 1, "{path}");
        assert_eq!(result["exclusive_wall_ms"], json!({"git":8,"unknown":2}));
    }
}

#[test]
fn complete_capture_can_still_leave_unattributed_wall_time() {
    let mut status = metric();
    status["duration_ms"] = json!(2561);
    status["knowledge_coverage"]["duration_ms"] = json!(2561);
    status["latency_attribution"]["elapsed_ms"] = json!(2561);
    status["latency_attribution"]["exclusive_wall_ms"] =
        json!({"broker_service":128,"git":1254,"unknown":1179});
    let (view, partial) = comparison(Some(&[status.clone(), status]));
    assert!(partial);
    let a = &view["baseline"];
    assert_eq!(a["event_coverage"], 1.0);
    assert_eq!(a["wall_time_coverage"], 1382.0 / 2561.0);
    assert_eq!(a["attributed_ms"], 1382);
    assert_eq!(a["unknown_ms"], 1179);
    assert_eq!(a["reasons"], json!(["unattributed_wall_time"]));
    assert_eq!(a["engine_status"], "no_engine_samples");
    assert!(a["engine_mean_ms"].is_null());
}

#[test]
fn distinguish_missing_logs_empty_logs_and_zero_durations() {
    for (rows, status) in [(None, "unavailable"), (Some(&[][..]), "empty")] {
        let (view, partial) = comparison(rows);
        assert!(partial);
        assert_eq!(view["log_status"], status);
        assert!(view["delta_ms"].is_null());
        assert!(view["candidate"]["elapsed_ms"].is_null());
    }
    let mut row = metric();
    row["duration_ms"] = json!(0);
    row["knowledge_coverage"]["duration_ms"] = json!(0);
    row["latency_attribution"]["elapsed_ms"] = json!(0);
    row["latency_attribution"]["exclusive_wall_ms"] = json!({"unknown":0});
    let result = aggregate(&[row]);
    assert!(result["wall_time_coverage"].is_null());
    assert_eq!(result["reasons"], json!(["zero_elapsed"]));
}

#[test]
fn engine_enrollment_requires_valid_duration_and_compacted_evidence() {
    let mut row = metric();
    row["latency_attribution"]["exclusive_wall_ms"] = json!({"git":10,"unknown":0});
    assert!(!comparison(Some(&[row.clone(), row.clone()])).1);
    row["command"] = json!("explore");
    assert_eq!(aggregate(std::slice::from_ref(&row))["engine_samples"], 0);
    for field in ["phase_timings_ms", "phase_counts"] {
        let mut engine = row.clone();
        engine[field] = json!({"engine_metric_enrollment":1});
        let mut invalid = engine.clone();
        invalid["duration_ms"] = json!(9);
        let result = aggregate(&[metric(), engine, invalid]);
        assert_eq!(result["engine_samples"], 1);
        assert_eq!(result["engine_mean_ms"], 10.0);
        assert_eq!(result["unknown"], 1);
    }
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
fn telemetry_reads_only_the_requested_root_and_masks_sensitive_fields() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join(".aethyme/logs");
    assert!(window(tmp.path()).is_none());
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("command-metrics.jsonl");
    std::fs::write(&file, format!("{}\n{}\n", metric(), metric())).unwrap();
    let (view, partial) = comparison(window(tmp.path()).as_deref());
    assert!(partial);
    assert_eq!(view["log_status"], "observed");
    assert_eq!(view["candidate"]["wall_time_coverage"], 0.8);
    assert!(!view.to_string().contains("private"));
}
