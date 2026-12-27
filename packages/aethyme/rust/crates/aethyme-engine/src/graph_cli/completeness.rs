//! Pretty JSON with a stable key order.

use super::*;

pub(crate) fn emit_completeness_signals(payload: &Value, out: &mut String) {
    if let Some(truncated) = payload.get("truncated").and_then(Value::as_bool) {
        out.push_str(&format!(
            "Truncated: {}",
            if truncated { "yes" } else { "no" }
        ));
        out.push('\n');
        if truncated && let Some(reason) = opt_str(payload, "reason") {
            out.push_str(&format!("Truncation reason: {reason}"));
            out.push('\n');
        }
    }
    match payload.get("confidence") {
        Some(value) if value.is_number() => {
            out.push_str(&format!("Confidence: {}\n", render_number(value)));
        }
        Some(Value::Object(confidence)) => {
            let anchor = confidence.get("anchor_confidence").filter(|v| !v.is_null());
            let scope = confidence.get("scope_confidence").filter(|v| !v.is_null());
            if anchor.is_some() || scope.is_some() {
                let fmt =
                    |v: Option<&Value>| v.map(render_number).unwrap_or_else(|| "n/a".to_string());
                out.push_str(&format!(
                    "Confidence: anchor={}, scope={}",
                    fmt(anchor),
                    fmt(scope)
                ));
                out.push('\n');
            }
        }
        _ => {}
    }
    if let Some(caps) = payload.get("caps").and_then(Value::as_object)
        && !caps.is_empty()
    {
        // Python: json.dumps(caps) — compact with ", "/": " separators,
        // insertion order == sorted here is acceptable only if the
        // engine emits caps sorted; caps objects are small fixed maps
        // emitted in code order which is alphabetical today.
        let rendered: Vec<String> = caps
            .iter()
            .map(|(k, v)| format!("\"{k}\": {}", render_number(v)))
            .collect();
        out.push_str(&format!("Caps: {{{}}}", rendered.join(", ")));
        out.push('\n');
    }
}

pub(crate) fn render_number(value: &Value) -> String {
    // Match Python's str() for ints and floats appearing in JSON.
    if let Some(i) = value.as_i64() {
        return i.to_string();
    }
    if let Some(f) = value.as_f64() {
        return format!("{f}");
    }
    value.to_string()
}

pub(super) fn capitalize(label: &str) -> String {
    let mut chars = label.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

pub(super) fn title_case(label: &str) -> String {
    label
        .split('_')
        .map(capitalize)
        .collect::<Vec<_>>()
        .join(" ")
}
