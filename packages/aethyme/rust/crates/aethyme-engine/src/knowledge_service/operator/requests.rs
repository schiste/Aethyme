//! Public projection of locally observed CLI requests. Never echo log labels.
use serde_json::{Value, json};
pub(super) fn summary(rows: &[Value]) -> Value {
    let mut durations = Vec::new();
    let mut cpu = Vec::new();
    let mut rss = Vec::new();
    let mut bytes = Vec::new();
    let (
        mut partial,
        mut stale,
        mut failures,
        mut missing,
        mut empty,
        mut searches,
        mut citations,
        mut omitted,
    ) = (0, 0, 0, 0, 0, 0, 0u64, 0u64);
    for row in rows {
        if !row["command"]
            .as_str()
            .is_some_and(|s| s.starts_with("knowledge."))
        {
            continue;
        }
        let data = &row["knowledge_request"];
        let Some(ms) = row["duration_ms"].as_u64() else {
            missing += 1;
            continue;
        };
        if data["schema_version"] != 1 {
            missing += 1;
            continue;
        }
        match data["status"].as_str() {
            Some("ok") if row["exit"] == 0 => {}
            Some("partial") if row["exit"] == 0 => partial += 1,
            Some("stale") => stale += 1,
            _ => failures += 1,
        }
        durations.push(ms);
        if let Some(n) = data["citations"].as_u64().filter(|n| *n <= 32) {
            searches += 1;
            empty += usize::from(n == 0);
            citations += n;
            omitted = omitted.saturating_add(data["omitted"].as_u64().unwrap_or_default());
        }
        if let Some(total) = ["user", "system", "children_user", "children_system"]
            .into_iter()
            .try_fold(0u64, |sum, k| sum.checked_add(row["cpu_ms"][k].as_u64()?))
        {
            cpu.push(total);
        }
        if let Some(n) = row["peak_rss_bytes"].as_u64() {
            rss.push(n);
        }
        if let Some(n) = row["output_bytes"].as_u64() {
            bytes.push(n);
        }
    }
    let count = durations.len();
    json!({"samples":count,"missing":missing,"partial":partial,"stale":stale,"other_failures":failures,
      "retrievals":searches,"empty":empty,"citations":citations,"omitted":omitted,
      "duration_ms":distribution(durations),"cpu_ms":distribution(cpu),"peak_rss_bytes":distribution(rss),
      "output_bytes":distribution(bytes),"quality":"requires_labels"})
}
fn distribution(mut values: Vec<u64>) -> Value {
    values.sort_unstable();
    let n = values.len();
    json!({"n":n,"p50":(n>0).then(||values[(n-1)/2]),"p95":(n>=20).then(||values[(n*95).div_ceil(100)-1]),"max":values.last()})
}
#[test]
fn separates_no_match_from_missing_and_masks_arbitrary_labels() {
    let valid = json!({"command":"knowledge.brief","exit":0,"duration_ms":8,
    "knowledge_request":{"schema_version":1,"status":"partial","citations":0,"omitted":2,"body":"PRIVATE"},
    "cpu_ms":{"user":3,"system":2,"children_user":1,"children_system":0}});
    let no_metric = json!({"command":"knowledge.PRIVATE","duration_ms":99});
    let v = summary(&[valid, no_metric, json!({"command":"status"})]);
    assert_eq!(v["samples"], 1);
    assert_eq!(v["missing"], 1);
    assert_eq!(v["empty"], 1);
    assert_eq!(v["cpu_ms"]["p50"], 6);
    assert!(v["peak_rss_bytes"]["max"].is_null());
    assert!(v["duration_ms"]["p95"].is_null());
    assert!(!v.to_string().contains("PRIVATE"));
}
