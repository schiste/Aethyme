//! Opt-in local comparison of two pinned, matching command populations.
use super::{Parsed, UsageError, open_broker};
use crate::cli_output::out;
use crate::metric_window::{Series, history};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

mod compare;
mod sample;
#[cfg(test)]
mod tests;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Cohort {
    fixture: String,
    host: String,
    workload: String,
    domain: String,
    concurrency: String,
}

impl Cohort {
    // Match by local fingerprints. No caller-supplied label reaches an export.
    fn key(&self) -> Option<String> {
        let fields = [
            &self.fixture,
            &self.host,
            &self.workload,
            &self.domain,
            &self.concurrency,
        ];
        if fields.iter().any(|s| s.trim().is_empty() || s.len() > 128) {
            return None;
        }
        Some(format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&fields).ok()?)
        ))
    }
}

pub(super) fn recording_key() -> Option<String> {
    if !crate::metric_window::enabled() {
        return None;
    }
    let raw = std::env::var("AETHYME_MEASUREMENT_COHORT").ok()?;
    if raw.len() > 2048 {
        return None;
    }
    serde_json::from_str::<Cohort>(&raw).ok()?.key()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Period {
    from_ms: i64,
    until_ms: i64,
    version: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    baseline: Period,
    candidate: Period,
    cohort: Cohort,
    command: String,
}

pub(super) fn run(parsed: &Parsed, raw: &str, format: &str) -> Result<(), UsageError> {
    if !crate::metric_window::enabled() || parsed.window.is_some() {
        return Err(UsageError::Message(
            "scorecards require AETHYME_KNOWLEDGE_M0=1 and pinned periods without --window".into(),
        ));
    }
    let _span = crate::phase_telemetry::span("metrics_scorecard");
    let started = std::time::Instant::now();
    if raw.len() > 4096 {
        return Err(UsageError::Message("scorecard request too long".into()));
    }
    let request: Request = serde_json::from_str(raw)
        .map_err(|_| UsageError::Message("invalid pinned scorecard request".into()))?;
    let key = request
        .cohort
        .key()
        .ok_or_else(|| UsageError::Message("missing or oversized cohort field".into()))?;
    let a = &request.baseline;
    let b = &request.candidate;
    if request.command.trim().is_empty()
        || a.version.is_empty()
        || b.version.is_empty()
        || a.from_ms < 0
        || a.until_ms <= a.from_ms
        || b.from_ms < a.until_ms
        || b.until_ms <= b.from_ms
        || b.until_ms - b.from_ms != a.until_ms - a.from_ms
        || b.until_ms > crate::audit::utc_now_ms()
    {
        return Err(UsageError::Message("expected a command, releases and disjoint equal-length UTC periods in chronological order".into()));
    }
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    let path = broker
        .main_root()
        .join(".aethyme/logs/command-metrics.jsonl");
    let mut stats = Series::default();
    let mut left = sample::Sample::default();
    let mut right = sample::Sample::default();
    let mut missing_cohort = 0usize;
    let window = crate::insights::Window {
        from_ms: a.from_ms,
        until_ms: b.until_ms,
    };
    history::read(&path, window, &mut stats, |row| {
        if row["command"] != request.command {
            return;
        }
        let ts = row["ts"].as_i64().unwrap_or_default();
        let (period, sample) = if ts < a.until_ms {
            (a, &mut left)
        } else if ts >= b.from_ms {
            (b, &mut right)
        } else {
            return;
        };
        let Some(version) = row.get("aethyme_version").and_then(Value::as_str) else {
            missing_cohort += 1;
            return;
        };
        if version != period.version {
            return;
        }
        match row.get("measurement_cohort").and_then(Value::as_str) {
            Some(found) if found == key => sample.observe(row),
            None => missing_cohort += 1,
            _ => {}
        }
    });
    let mut report = compare::report(&left, &right, &stats, missing_cohort);
    for (name, period) in [("baseline", a), ("candidate", b)] {
        let mut coverage = crate::metric_window::Report {
            window: crate::insights::Window {
                from_ms: period.from_ms,
                until_ms: period.until_ms,
            },
            series: Default::default(),
        };
        let hits = broker.store().metric_events("gate.cached", &mut coverage)?;
        let saved: i64 = hits
            .iter()
            .filter_map(|e| {
                serde_json::from_str::<Value>(e.payload_json.as_deref()?).ok()?["saved_ms"].as_i64()
            })
            .sum();
        let gates = broker.store().metric_gates(&mut coverage)?;
        report[name]["repository_context"] = json!({"scope":"whole_repository","gate_runs":gates.iter().map(|(_,n,_)|n).sum::<i64>(),
            "hits":hits.len(),"observed_saved_ms":saved,"coverage":coverage.json()});
    }
    report["query_us"] = json!(u64::try_from(started.elapsed().as_micros()).ok());
    if format == "json" {
        out!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        out!("{}", compare::table(&report));
    }
    Ok(())
}
