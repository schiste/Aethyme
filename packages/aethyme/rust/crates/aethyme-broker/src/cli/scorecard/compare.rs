use super::{Series, sample::Sample};
use serde_json::{Value, json};

pub(super) fn report(a: &Sample, b: &Sample, stats: &Series, unmatched: usize) -> Value {
    let baseline = a.json();
    let candidate = b.json();
    let reason = if stats.state() != "observed" {
        Some("incomplete_history")
    } else if unmatched != 0 {
        Some("missing_cohort")
    } else if a.durations.len() < 20 || b.durations.len() < 20 {
        Some("insufficient_samples")
    } else if a.incomplete + b.incomplete > 0 {
        Some("incomplete_stages")
    } else if a.sums.keys().ne(b.sums.keys()) {
        Some("different_stages")
    } else {
        None
    };
    let delta = reason.is_none().then(|| {
        let change = |k: &str| {
            b.sums[k] as f64 / b.durations.len() as f64
                - a.sums[k] as f64 / a.durations.len() as f64
        };
        let largest = a
            .sums
            .keys()
            .copied()
            .filter(|k| change(k) > 0.0)
            .max_by(|x, y| change(x).total_cmp(&change(y)));
        let owners: std::collections::BTreeMap<_, _> =
            a.sums.keys().map(|&k| (k, change(k))).collect();
        json!({"p95_ms":candidate["p95_ms"].as_f64().unwrap()-baseline["p95_ms"].as_f64().unwrap(),
            "largest_mean_increase":largest,"mean_delta_ms":owners})
    });
    json!({"schema":"aethyme.broker.scorecard/v1","baseline":baseline,"candidate":candidate,
        "comparison":delta,"refused_reason":reason,"source":stats,"history_state":stats.state(),
        "missing_cohort":unmatched,"quality":{"state":"unmeasured"},
        "evidence":["command-metrics.jsonl","broker advanced insights","broker advanced metrics"]})
}

pub(super) fn table(report: &Value) -> String {
    let mut rows = Vec::new();
    for period in ["baseline", "candidate"] {
        let v = &report[period];
        rows.push(format!(
            "{period} n={} p50={} p95={} p99={} ms success={} incomplete={}",
            v["n"], v["p50_ms"], v["p95_ms"], v["p99_ms"], v["success_rate"], v["incomplete"]
        ));
    }
    if let Some(reason) = report["refused_reason"].as_str() {
        rows.push(format!("Comparison unavailable ({reason})"));
    } else {
        rows.push(format!(
            "p95 change {} ms, largest mean increase {}",
            report["comparison"]["p95_ms"], report["comparison"]["largest_mean_increase"]
        ));
    }
    rows.push("Quality unmeasured".into());
    rows.join("\n")
}
