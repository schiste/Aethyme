//! Option values and compact JSON.

use super::*;

pub(super) fn render_scope(payload: &Value) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "Task: {}\n",
        payload["task"].as_str().unwrap_or_default()
    ));
    for (key, heading) in [
        ("in_scope_files", "In-scope files:"),
        ("in_scope_areas", "In-scope areas:"),
        ("out_of_scope", "Out of scope:"),
    ] {
        if let Some(items) = payload.get(key).and_then(Value::as_array)
            && !items.is_empty()
        {
            out.push_str(heading);
            out.push('\n');
            for item in items {
                out.push_str(&value_reason_line(item));
            }
        }
    }
    if let Some(risks) = payload.get("risks").and_then(Value::as_array)
        && !risks.is_empty()
    {
        out.push_str("Risks:\n");
        for item in risks {
            out.push_str(&format!("- {}\n", item.as_str().unwrap_or_default()));
        }
    }
    emit_completeness_signals(payload, &mut out);
    out
}

pub(super) fn render_task_expand(payload: &Value) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "Node: {}\n",
        payload["node"].as_str().unwrap_or_default()
    ));
    for section in ["dependencies", "impact", "docs", "configs", "risks"] {
        let Some(items) = payload.get(section).and_then(Value::as_array) else {
            continue;
        };
        if items.is_empty() {
            continue;
        }
        let mut heading: String = section.chars().next().unwrap().to_uppercase().collect();
        heading.push_str(&section[1..]);
        out.push_str(&format!("{heading}:\n"));
        for item in items {
            out.push_str(&format!("- {}\n", item.as_str().unwrap_or_default()));
        }
    }
    emit_completeness_signals(payload, &mut out);
    out
}
