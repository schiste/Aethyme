use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

pub(super) const BUCKETS: &[&str] = &[
    "broker_service",
    "child_process_wait",
    "git",
    "network_provider_wait",
    "repository_setup",
    "repository_dependency",
    "hook_execution",
    "repository_test",
    "ci_queue_wait",
    "ci_execution",
    "lock_wait",
    "capacity_wait",
    "human_agent_idle",
    "unknown",
];
#[derive(Default)]
pub(super) struct Sample {
    pub durations: Vec<u64>,
    pub sums: BTreeMap<&'static str, u128>,
    pub incomplete: usize,
    successes: usize,
    observed: u128,
    expected: u128,
    cpu: Vec<u64>,
    rss: Vec<u64>,
    bytes: Vec<u64>,
    sessions: std::collections::BTreeSet<i64>,
}

impl Sample {
    pub fn observe(&mut self, row: &Map<String, Value>) {
        let Some(ms) = row.get("duration_ms").and_then(Value::as_u64) else {
            self.incomplete += 1;
            return;
        };
        self.durations.push(ms);
        let exit = row.get("exit").and_then(Value::as_u64);
        self.successes += usize::from(exit == Some(0));
        if let Some(id) = row.get("session_id").and_then(Value::as_i64) {
            self.sessions.insert(id);
        }
        for (key, values) in [
            ("cpu_ms", &mut self.cpu),
            ("peak_rss_bytes", &mut self.rss),
            ("output_bytes", &mut self.bytes),
        ] {
            let raw = row.get(key).unwrap_or(&Value::Null);
            let value = if key == "cpu_ms" && raw.is_object() {
                ["user", "system", "children_user", "children_system"]
                    .into_iter()
                    .try_fold(0u64, |sum, k| sum.checked_add(raw[k].as_u64()?))
            } else {
                raw.as_u64()
            };
            if let Some(n) = value {
                values.push(n);
            }
        }
        let coverage = row.get("knowledge_coverage").unwrap_or(&Value::Null);
        let expected = coverage["expected"].as_u64();
        let observed = coverage["observed"].as_u64();
        self.expected += u128::from(expected.unwrap_or_default());
        self.observed += u128::from(observed.unwrap_or_default());
        let latency = row.get("latency_attribution").unwrap_or(&Value::Null);
        let parts = &latency["exclusive_wall_ms"];
        let sum: u128 = BUCKETS
            .iter()
            .filter_map(|&k| parts[k].as_u64().map(u128::from))
            .sum();
        if exit.is_none()
            || coverage["schema_version"] != 1
            || expected.is_none_or(|n| n == 0)
            || expected != observed
            || coverage["open"] != 0
            || latency["schema_version"] != 1
            || latency["elapsed_ms"] != ms
            || latency["censored_spans"] != 0
            || latency["dropped_spans"] != 0
            || sum != u128::from(ms)
            || parts["unknown"].as_u64().is_none()
            || parts.as_object().is_none_or(|m| {
                m.iter()
                    .any(|(k, v)| !BUCKETS.contains(&k.as_str()) || !v.is_u64())
            })
        {
            self.incomplete += 1;
            return;
        }
        for &bucket in BUCKETS {
            if let Some(n) = parts[bucket].as_u64() {
                *self.sums.entry(bucket).or_default() += u128::from(n);
            }
        }
    }

    pub fn json(&self) -> Value {
        let n = self.durations.len();
        let mut sorted = self.durations.clone();
        sorted.sort_unstable();
        let pct = |p: usize, min| (n >= min).then(|| sorted[(n * p).div_ceil(100) - 1]);
        let summary = |values: &[u64]| json!({"samples":values.len(),"mean":(!values.is_empty()).then(||values.iter().map(|n| *n as f64).sum::<f64>()/values.len() as f64)});
        json!({"n":n,"p50_ms":pct(50,1),"p95_ms":pct(95,20),"p99_ms":pct(99,100),
            "success_rate":(n>0).then_some(self.successes as f64/n as f64),
            "incomplete":self.incomplete,"observed":self.observed,"expected":self.expected,
            "session_count":self.sessions.len(),"cpu_ms":summary(&self.cpu),
            "peak_rss_bytes":summary(&self.rss),"output_bytes":summary(&self.bytes),
            "exclusive_wall_ms":self.sums})
    }
}
