//! CLI-scoped observer. No request can choose a log location or a metric name.
use super::*;
use std::cell::RefCell;
use std::path::PathBuf;
thread_local! {
    static MAIN: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    static SAMPLE: RefCell<Option<Value>> = const { RefCell::new(None) };
}
pub trait Observer {
    fn begin(&mut self);
    fn finish(&mut self, exit: u8, bytes: usize, sample: Option<Value>);
}

pub fn observed(args: &[String], main: &Path, observer: &mut dyn Observer) -> u8 {
    let previous = MAIN.replace(Some(main.to_path_buf()));
    let old = SAMPLE.take();
    observer.begin();
    let code = super::transport::run_with(args, Some(observer));
    if args.first().is_none_or(|a| a != "mcp") || code != 0 {
        observer.finish(code, 0, SAMPLE.take());
    }
    SAMPLE.replace(old);
    MAIN.replace(previous);
    code
}

pub(super) fn main_root(root: &Path) -> PathBuf {
    MAIN.with_borrow(|p| p.clone())
        .unwrap_or_else(|| root.to_path_buf())
}

pub(super) fn capture(op: &str, reply: &Value) {
    if !MAIN.with_borrow(Option::is_some) {
        return;
    }
    let op = match op {
        "brief" | "search" | "read" | "impact" | "context" | "review" | "telemetry" | "health"
        | "verify" | "editorial" | "capabilities" | "reading-list" | "handoff" | "neighborhood"
        | "obligations" | "artifact" | "explain" | "export" | "propose" | "preview" | "link"
        | "transition" | "curate" | "enroll" | "mint-id" | "ask" | "apply" | "approve"
        | "reject" | "coverage" | "publish" => op,
        _ => "invalid",
    };
    // Only these fixed words may reach the log; anything else is "unknown".
    let status = reply["status"]
        .as_str()
        .filter(|status| {
            matches!(
                *status,
                "ok" | "partial"
                    | "invalid"
                    | "unavailable"
                    | "stale"
                    | "denied"
                    | "cancelled"
                    | "approval_required"
                    | "blocked"
                    | "unchanged"
                    | "incompatible"
            )
        })
        .unwrap_or("unknown");
    let result = &reply["result"];
    let hits = result["untrusted_evidence"]
        .as_array()
        .or_else(|| result["citations"].as_array());
    let mut sample = json!({"schema_version":1,"operation":op,"status":status});
    if let Some(rows) = hits {
        sample["projection"] = super::evidence::projection(rows);
        sample["citations"] = json!(rows.len());
        sample["omitted"] = json!(result["omitted"].as_u64().unwrap_or_default());
        sample["citation_bytes"] = json!(rows.iter().map(|r| r.to_string().len()).sum::<usize>());
    }
    if let Some(stages) = super::evidence::take() {
        sample["ranking"] = stages;
    }
    if result["trust_policy"]["degraded"] == true {
        sample["navigation_only"] = json!(true);
    }
    if reply["next_cursor"].is_number() {
        sample["more_pages"] = json!(true);
    }
    SAMPLE.set(Some(sample));
}

pub(super) fn emitted(observer: &mut Option<&mut dyn Observer>, exit: u8, bytes: usize) {
    if let Some(recorder) = observer.as_deref_mut() {
        recorder.finish(exit, bytes, SAMPLE.take());
    }
}
