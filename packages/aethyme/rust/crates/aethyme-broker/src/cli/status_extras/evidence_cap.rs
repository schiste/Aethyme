//! Capping the evidence of advice entries.

use super::*;

/// Cap the evidence of every advice entry in `document["advice"]` (the full
/// and `--summary` documents) and in `document["session"]["advice"]`.
/// Returns how many entries were truncated.
pub(crate) fn cap_document_advice_evidence(document: &mut Value) -> usize {
    if !evidence_cap_enabled() {
        return 0;
    }
    let mut truncated = 0;
    if let Some(advice) = document.get_mut("advice").and_then(Value::as_array_mut) {
        truncated += cap_advice_list(advice);
    }
    if let Some(advice) = document
        .get_mut("session")
        .and_then(|session| session.get_mut("advice"))
        .and_then(Value::as_array_mut)
    {
        truncated += cap_advice_list(advice);
    }
    truncated
}

fn cap_advice_list(advice: &mut [Value]) -> usize {
    advice
        .iter_mut()
        .filter_map(Value::as_object_mut)
        .map(|entry| usize::from(cap_entry(entry)))
        .sum()
}

/// Truncate one entry's `evidence` in place when it is over the cap. The
/// field keeps its name and type (an array of strings); the sibling
/// `evidence_truncation` says how many there were and how to see them all.
fn cap_entry(entry: &mut serde_json::Map<String, Value>) -> bool {
    let Some(evidence) = entry.get("evidence").and_then(Value::as_array) else {
        return false;
    };
    let bytes = serde_json::to_vec(evidence).map_or(0, |encoded| encoded.len());
    if bytes <= EVIDENCE_CAP_BYTES {
        return false;
    }
    let count = evidence.len();
    let mut kept = Vec::new();
    let mut used = 0;
    for item in evidence {
        if kept.len() == KEPT_EVIDENCE_ITEMS {
            break;
        }
        let item = match item.as_str() {
            Some(text) => Value::String(truncate_text(text, KEPT_ITEM_BYTES)),
            None => item.clone(),
        };
        let size = serde_json::to_vec(&item).map_or(0, |encoded| encoded.len()) + 1;
        if !kept.is_empty() && used + size > KEPT_EVIDENCE_BYTES {
            break;
        }
        used += size;
        kept.push(item);
    }
    let shown = kept.len();
    entry.insert("evidence".into(), Value::Array(kept));
    entry.insert(
        "evidence_truncation".into(),
        json!({
            "truncated": true,
            "count": count,
            "shown": shown,
            "omitted": count - shown,
            "evidence_bytes": bytes,
            "cap_bytes": EVIDENCE_CAP_BYTES,
            "command": UNCAPPED_EVIDENCE_COMMAND,
        }),
    );
    true
}

/// `text` cut to at most `limit` bytes on a character boundary, marked when cut.
fn truncate_text(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_string();
    }
    let mut end = limit;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}... ({} bytes)", &text[..end], text.len())
}
