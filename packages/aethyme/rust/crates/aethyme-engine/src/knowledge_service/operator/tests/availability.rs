use super::*;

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
