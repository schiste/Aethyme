//! Pair milestones only inside one release and one session. Input can arrive
//! out of order when a child finishes before the enclosing broker command.
use super::percentile;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Sessions(BTreeMap<u64, Vec<Call>>);

struct Call {
    begin: u64,
    end: u64,
    kind: Kind,
    queue: Option<u64>,
}

#[derive(PartialEq, Eq)]
enum Kind {
    Start,
    Ready,
    Verified,
    Other,
}

// Never include a refusal or a successful no-gate submit in the delivery sample.
const fn verified_submit(exit: u64, ran_gates: bool) -> bool {
    exit == 0 && ran_gates
}
const _: () = {
    assert!(!verified_submit(1, true));
    assert!(!verified_submit(0, false));
    assert!(verified_submit(0, true));
};

impl Sessions {
    pub(super) fn observe(&mut self, command: &str, row: &Map<String, Value>) {
        let field = |key: &str| row.get(key).and_then(Value::as_u64);
        let (Some(id), Some(end), Some(duration), Some(exit)) = (
            field("session_id"),
            field("ts"),
            field("duration_ms"),
            field("exit"),
        ) else {
            return;
        };
        let Some(begin) = end.checked_sub(duration) else {
            return;
        };
        let gates = ["phase_timings_ms", "phase_counts"].iter().any(|key| {
            row.get(*key)
                .and_then(|v| v["gate_execution"].as_u64())
                .is_some_and(|n| n > 0)
        });
        let kind = match (command, exit) {
            ("start", 0) => Kind::Start,
            ("prepare", 0) => Kind::Ready,
            ("submit", code) if verified_submit(code, gates) => Kind::Verified,
            _ => Kind::Other,
        };
        let queue = row
            .get("attribution")
            .and_then(|a| a["queue_wait_ms"].as_u64())
            .filter(|&ms| ms <= duration);
        self.0.entry(id).or_default().push(Call {
            begin,
            end,
            kind,
            queue,
        });
    }

    pub(super) fn report(self) -> Value {
        let mut started = 0;
        let mut ready = vec![];
        let mut verified = vec![];
        let mut observed = vec![];
        let mut gaps = vec![];
        let mut submit = vec![];
        let mut queue = vec![];
        let mut work = vec![];
        for mut calls in self.0.into_values() {
            calls.sort_unstable_by_key(|c| (c.begin, c.end));
            let Some(start) = calls.iter().find(|c| c.kind == Kind::Start) else {
                continue;
            };
            started += 1;
            let first = |kind| {
                calls
                    .iter()
                    .filter(|c| c.kind == kind && c.begin >= start.end)
                    .min_by_key(|c| c.end)
            };
            let delivery = first(Kind::Verified);
            if let Some(prep) =
                first(Kind::Ready).filter(|p| delivery.is_none_or(|d| p.end <= d.begin))
            {
                ready.push(prep.end - start.begin);
            }
            let Some(done) = delivery else { continue };
            verified.push(done.end - start.begin);
            submit.push(done.end - done.begin);
            // Union clipped intervals. A wrapped command can itself run broker
            // calls. Queue attribution has no offsets, so never sum overlapping
            // rows or treat an uninstrumented call as zero wait.
            let mut cursor = start.begin;
            let mut active = 0;
            let mut wait = Some(0u64);
            for call in &calls {
                if call.begin >= done.begin {
                    break;
                }
                if call.end <= start.begin {
                    continue;
                }
                let end = call.end.min(done.begin);
                active += end.saturating_sub(cursor.max(call.begin));
                wait = if call.begin < cursor || call.end > done.begin {
                    None
                } else {
                    wait.zip(call.queue).map(|(a, b)| a + b)
                };
                cursor = cursor.max(end);
            }
            observed.push(active);
            gaps.push(done.begin - start.begin - active);
            if let Some(ms) = wait {
                queue.push(ms);
                work.push(active - ms);
            }
        }
        json!({
            "started": started,
            "ready": distribution(ready),
            "verified": distribution(verified),
            "pre_submit_command": distribution(observed),
            "pre_submit_unobserved": distribution(gaps),
            "pre_submit_queue": distribution(queue),
            "pre_submit_non_queue": distribution(work),
            "verified_submit": distribution(submit),
        })
    }
}

fn distribution(mut times: Vec<u64>) -> Value {
    times.sort_unstable();
    let at = |p| (!times.is_empty()).then(|| percentile(&times, p));
    json!({"count": times.len(), "p50_ms": at(50), "p90_ms": at(90), "p95_ms": at(95)})
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scoreboard::by_release;

    fn call(command: &str, begin: u64, end: u64) -> Value {
        json!({"command":command, "session_id":1, "ts":end, "duration_ms":end-begin,
               "aethyme_version":"v1", "exit":0, "attribution":{"queue_wait_ms":1}})
    }

    fn verified(begin: u64, end: u64) -> Value {
        let mut v = call("submit", begin, end);
        v["phase_counts"] = json!({"gate_execution":1});
        v
    }

    fn report(rows: &[Value]) -> Value {
        let log = rows.iter().map(Value::to_string).collect::<Vec<_>>();
        by_release(log.iter().map(String::as_str))[0]["delivery"].clone()
    }

    #[test]
    fn first_successful_milestones_ignore_retries_and_no_gate_submits() {
        let mut failed = verified(40, 45);
        failed["exit"] = json!(4);
        let d = report(&[
            verified(60, 70),
            failed,
            call("submit", 45, 50),
            call("prepare", 25, 30),
            call("start", 10, 20),
            call("prepare", 30, 35),
            verified(80, 95),
        ]);
        assert_eq!(d["ready"]["p50_ms"], 20);
        assert_eq!(d["verified"]["count"], 1);
        assert_eq!(d["verified"]["p90_ms"], 60);
        assert_eq!(d["pre_submit_command"]["p50_ms"], 30);
        assert_eq!(d["pre_submit_unobserved"]["p50_ms"], 20);
        assert_eq!(d["verified_submit"]["p50_ms"], 10);
        assert_eq!(d["pre_submit_queue"]["p50_ms"], 5);
        assert_eq!(d["pre_submit_non_queue"]["p50_ms"], 25);
    }

    #[test]
    fn overlapping_commands_count_once_and_queue_split_is_unknown() {
        let mut done = call("submit", 90, 100);
        done["phase_timings_ms"] = json!({"gate_execution":3});
        let d = report(&[
            call("start", 5, 10),
            call("exec", 20, 95),
            call("status", 25, 35),
            done,
        ]);
        assert_eq!(d["pre_submit_command"]["p50_ms"], 75);
        assert_eq!(d["pre_submit_unobserved"]["p50_ms"], 10);
        assert_eq!(d["pre_submit_queue"]["count"], 0);
        assert!(d["pre_submit_non_queue"]["p90_ms"].is_null());
    }

    #[test]
    fn missing_evidence_and_unrelated_sessions_do_not_complete_delivery() {
        let mut other = verified(35, 40);
        other["session_id"] = json!(2);
        let mut upgrade = verified(40, 50);
        upgrade["aethyme_version"] = json!("v2");
        let mut missing = verified(50, 60);
        missing["exit"] = Value::Null;
        let d = report(&[
            call("start", 10, 20),
            other,
            upgrade,
            missing,
            verified(1, 3),
        ]);
        assert_eq!(d["started"], 1);
        assert_eq!(d["verified"]["count"], 0);
        assert!(d["ready"]["p50_ms"].is_null());
    }
}
