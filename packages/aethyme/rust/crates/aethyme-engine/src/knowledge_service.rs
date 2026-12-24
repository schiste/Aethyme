//! K6 schema v1. The repository and authorization are host inputs, never request fields.
use aethyme_graph_storage::knowledge as store;
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::Path;
pub(crate) mod companion;
mod covered;
pub(crate) mod curate;
mod dispatch;
mod editorial;
mod enrollment;
pub mod evidence;
mod help;
pub(crate) mod limits;
mod meter;
pub mod publish;
pub use meter::{Observer, observed};
mod transport;
pub mod written;
pub use transport::{rpc, run};
#[cfg(test)]
pub(crate) mod test_support;
#[cfg(test)]
mod tests;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    schema_version: u32,
    operation: String,
    #[serde(default)]
    revision: String,
    #[serde(default)]
    request: String,
    #[serde(default)]
    limit: Option<usize>,
    #[serde(default)]
    cursor: usize,
    mutation: Option<String>,
    edit: Option<editorial::Edit>,
    noop_reason: Option<String>,
    collection: Option<String>,
    target: Option<String>,
    cancelled: Option<bool>,
}

pub fn schema() -> Value {
    json!({"type":"object","additionalProperties":false,"required":["schema_version","operation"],
        "properties":{"schema_version":{"type":"integer","const":1},
        "operation":{"type":"string","enum":["capabilities","brief","editorial","search","context","explain","read","impact","artifact","verify","obligations","export","review","preview","telemetry","health","handoff","reading-list","neighborhood","propose","link","transition"]},
        "edit":editorial::schema(),"request":{"type":"string","maxLength":2048},"revision":{"type":"string"},"limit":{"type":"integer","minimum":1,"maximum":32},
        "cursor":{"type":"integer","minimum":0,"maximum":31},"collection":{"type":"string","const":"public"},"target":{"type":"string","maxLength":160},"cancelled":{"type":"boolean"},"noop_reason":{"type":"string","maxLength":500},"mutation":{"type":"string","description":"Canonical K2 request JSON including terminal LF"}}})
}

fn error(status: &str) -> Value {
    let remediation = match status {
        "incompatible" => "Upgrade the client and negotiate schema 1.",
        "cancelled" => "Start a fresh request when ready.",
        "approval_required" => {
            "Ask the owner with aethyme knowledge ask <record-id>, or have an authorized reviewer sign the exact preview statement. No approval is accepted from request data."
        }
        "blocked" => "Check repository policy, evidence and source visibility before retrying.",
        "denied" => "Use an explicitly authorized local writer.",
        "unchanged" => "The public selection already matches this revision.",
        "stale" => "Refresh capabilities and restart pagination.",
        "unavailable" => "Check enrollment, feature gates and snapshot integrity.",
        _ => "Check capabilities.input_schema and retry.",
    };
    let mut reply =
        json!({"schema_version":1,"ok":false,"status":status,"remediation":remediation});
    // A detail belongs to the refusal that noted it, so take it either way.
    if let Some(detail) = limits::take()
        && status == "invalid"
    {
        reply["detail"] = json!(detail);
    }
    reply
}

const SEND_LESS: &str = "Send a smaller request.";

pub fn handle(root: &Path, request: &str, write_authorized: bool) -> Value {
    process(root, write_authorized, || {
        let allowed = limits::REQUEST_BYTES;
        limits::check("bytes in the request", request.len(), allowed, SEND_LESS).ok()?;
        serde_json::from_str(request).ok()
    })
}

fn process(root: &Path, write_authorized: bool, decode: impl FnOnce() -> Option<Request>) -> Value {
    let _span = crate::phase_spans::span("knowledge_service");
    if !switch::on("AETHYME_KNOWLEDGE_K6", root) {
        return error("unavailable");
    }
    // The repository setting never grants writes: they still need the variable.
    let write_authorized = write_authorized && switch::explicitly_on(&["AETHYME_KNOWLEDGE_K6"]);
    drop(limits::take());
    let Some(input) = decode() else {
        return error("invalid");
    };
    drop(evidence::take());
    let start = std::time::Instant::now();
    let before = crate::phase_spans::completed_count();
    let operation = input
        .operation
        .get(..input.operation.len().min(24))
        .unwrap_or_default()
        .to_owned();
    let mut result = dispatch::call(root, input, write_authorized);
    meter::capture(&operation, &result);
    if std::env::var("AETHYME_KNOWLEDGE_M0").as_deref() == Ok("1") {
        let ms = start.elapsed().as_millis() as u64;
        let terminal = match result["status"].as_str() {
            Some("ok") => "success",
            Some("partial") => "partial",
            Some("denied") => "refusal",
            _ => "failure",
        };
        let measured = crate::phase_spans::completed_count() > before;
        let expected = if measured || ms >= 10 { 4 } else { 2 };
        let observed = 2 + 2 * usize::from(measured);
        result["knowledge_coverage"] = json!({"schema_version":1,"surface":"client_delivery","terminal":terminal,"duration_ms":ms,"expected":expected,"observed":observed,"open":0});
    }
    result
}
pub mod context;
mod operator;
mod protected;
pub mod switch;
