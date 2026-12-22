use super::*;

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
