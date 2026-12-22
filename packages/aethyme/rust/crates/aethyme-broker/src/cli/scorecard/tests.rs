use super::*;

fn period(count: usize, base: u64, complete: bool) -> sample::Sample {
    let mut sample = sample::Sample::default();
    for _ in 0..count {
        let row = json!({"duration_ms":base+2,"session_id":879,"exit":0,"path":"/private/path",
            "knowledge_coverage":{"schema_version":1,"expected":4,"observed":if complete {4} else {2},"open":0},
            "latency_attribution":{"schema_version":1,"elapsed_ms":base+2,"censored_spans":0,"dropped_spans":0,
                "exclusive_wall_ms":{"unknown":0,"git":base,"broker_service":2}}});
        sample.observe(row.as_object().unwrap());
    }
    sample
}

#[test]
fn scorecard_locates_slowdown_without_exporting_raw_labels() {
    let stats = Series {
        scanned: 40,
        included: 40,
        ..Default::default()
    };
    let result = compare::report(&period(20, 1, true), &period(20, 11, true), &stats, 0);
    assert_eq!(result["comparison"]["largest_mean_increase"], "git");
    assert_eq!(result["comparison"]["p95_ms"], 10.0);
    assert!(result["baseline"]["p99_ms"].is_null());
    assert!(!result.to_string().contains("/private"));
    assert!(!result.to_string().contains("879"));
    assert!(compare::table(&result).contains("git"));
}

#[test]
fn scorecard_withholds_deltas_for_insufficient_or_incomplete_populations() {
    let stats = Series {
        scanned: 40,
        included: 40,
        ..Default::default()
    };
    let a = period(20, 1, true);
    for (b, missing, reason) in [
        (period(19, 1, true), 0, "insufficient_samples"),
        (period(20, 1, false), 0, "incomplete_stages"),
        (period(20, 1, true), 1, "missing_cohort"),
    ] {
        let result = compare::report(&a, &b, &stats, missing);
        assert!(result["comparison"].is_null());
        assert_eq!(result["refused_reason"], reason);
    }
    let partial = Series {
        truncated: true,
        ..stats
    };
    assert_eq!(
        compare::report(&a, &a, &partial, 0)["refused_reason"],
        "incomplete_history"
    );
}

#[test]
fn scorecard_fixture_and_all_cohort_fields_must_match() {
    let mut a = Cohort {
        fixture: "fixture".into(),
        host: "laptop".into(),
        workload: "cold".into(),
        domain: "A".into(),
        concurrency: "10".into(),
    };
    let key = a.key().unwrap();
    a.fixture = "other".into();
    assert_ne!(a.key().unwrap(), key);
    a.domain.clear();
    assert!(a.key().is_none());
}

#[test]
fn dropped_or_unknown_spans_cannot_support_a_comparison() {
    for dropped in [json!(1), serde_json::Value::Null] {
        let row = json!({"duration_ms":3,"exit":0,
            "knowledge_coverage":{"schema_version":1,"expected":2,"observed":2,"open":0},
            "latency_attribution":{"schema_version":1,"elapsed_ms":3,"censored_spans":0,
                "dropped_spans":dropped,"exclusive_wall_ms":{"unknown":0,"git":3}}});
        let mut sample = sample::Sample::default();
        sample.observe(row.as_object().unwrap());
        assert_eq!(sample.incomplete, 1);
        assert!(sample.sums.is_empty());
    }
}

#[test]
fn knowledge_scorecard_accepts_real_process_cpu_shape_and_legacy_scalars() {
    let mut samples = sample::Sample::default();
    for raw in [
        json!({"user":3,"system":1,"children_user":2,"children_system":0}),
        json!(8),
        json!({"user":3}),
    ] {
        samples.observe(json!({"duration_ms":10,"cpu_ms":raw}).as_object().unwrap());
    }
    assert_eq!(samples.json()["cpu_ms"], json!({"samples":2,"mean":7.0}));
}
