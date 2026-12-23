//! What a session is told next: records it has not been sent, and earlier ones
//! that no longer hold. Only record identifiers and digests are stored.
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

#[derive(Default)]
pub(super) struct Delta {
    /// Saved once the output is acknowledged.
    pub state: Value,
    /// Selected records not yet sent in their present form.
    pub rows: Vec<Value>,
    /// Records sent earlier and no longer as shown; `None` when withdrawn.
    pub notices: Vec<(String, Option<Value>)>,
    /// The catalogue or branch failed, and whether anything had been sent.
    pub failure: Option<(&'static str, bool)>,
    /// Earlier evidence in an older state format must all be replaced.
    pub replace: bool,
    pub fresh: bool,
    pub selected: usize,
    pub dropped_sent: usize,
}

pub(super) fn delta(previous: &Value, view: &Value, known: &Value, fresh: bool) -> Delta {
    let rows = view["untrusted_evidence"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let shown = previous["held"].as_object().cloned().unwrap_or_default();
    let legacy = previous["held"].is_null()
        && previous["rows"]
            .as_array()
            .is_some_and(|rows| !rows.is_empty());
    let mut out = Delta {
        fresh,
        selected: rows.len(),
        ..Delta::default()
    };
    let failed = ["branch_changed", "unavailable"]
        .into_iter()
        .find(|status| view["status"] == *status);
    if let Some(status) = failed {
        let withdraw = legacy || !shown.is_empty();
        if withdraw || previous["status"] != status {
            out.failure = Some((status, withdraw));
        }
        out.state = json!({"status":status,"held":{}});
        return out;
    }
    out.replace = legacy;
    // A fresh agent has none of the earlier records in its context.
    let mut held = if fresh { Map::new() } else { shown.clone() };
    let mut selected = Vec::new();
    for row in rows {
        let id = row["id"].as_str().unwrap_or_default().to_owned();
        let mark = Value::String(mark(&row));
        selected.push(id.clone());
        if !fresh && shown.get(&id) == Some(&mark) {
            out.dropped_sent += 1;
            continue;
        }
        held.insert(id, mark);
        out.rows.push(row);
    }
    for (id, old) in shown.iter().filter(|(id, _)| !selected.contains(id)) {
        match known["held"].get(id) {
            Some(row) => {
                let now = mark(row);
                if old.as_str() != Some(now.as_str()) {
                    out.notices.push((id.clone(), Some(row.clone())));
                    if !fresh {
                        held.insert(id.clone(), Value::String(now));
                    }
                }
            }
            None => {
                out.notices.push((id.clone(), None));
                held.remove(id);
            }
        }
    }
    out.state = json!({"status":view["status"],"held":held});
    out
}

/// Digest of what an agent relies on. The excerpt depends on the request, so
/// the record revision stands for its wording.
fn mark(row: &Value) -> String {
    let source = Some(&row["source_check"]).filter(|check| **check != "current");
    let relied = json!([
        row["revision"],
        row["start_line"],
        row["end_line"],
        row["status"],
        row["editorial"],
        source,
    ]);
    format!("{:x}", Sha256::digest(relied.to_string().as_bytes()))
}
