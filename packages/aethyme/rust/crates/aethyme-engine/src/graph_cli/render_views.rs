//! Pretty JSON with a stable key order.

use super::*;

pub(super) fn render_node(payload: &Value) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "ID: {}",
        payload["id"].as_str().unwrap_or_default()
    ));
    out.push('\n');
    out.push_str(&format!(
        "Kind: {}",
        payload["kind"].as_str().unwrap_or_default()
    ));
    out.push('\n');
    out.push_str(&format!(
        "Label: {}",
        payload["label"].as_str().unwrap_or_default()
    ));
    out.push('\n');
    if let Some(confidence) = payload.get("confidence").filter(|v| !v.is_null()) {
        out.push_str(&format!("Confidence: {}", render_number(confidence)));
        out.push('\n');
    }
    if let Some(path) = opt_str(payload, "path") {
        out.push_str(&format!("Path: {path}"));
        out.push('\n');
    }
    if let Some(area) = opt_str(payload, "area") {
        out.push_str(&format!("Area: {area}"));
        out.push('\n');
    }
    if let Some(language) = opt_str(payload, "language") {
        out.push_str(&format!("Language: {language}"));
        out.push('\n');
    }
    if let Some(annotations) = payload.get("annotations").and_then(Value::as_array)
        && !annotations.is_empty()
    {
        out.push_str("Annotations:");
        out.push('\n');
        for annotation in annotations {
            out.push_str(&format!("- {}", annotation.as_str().unwrap_or_default()));
            out.push('\n');
        }
    }
    emit_completeness_signals(payload, &mut out);
    out
}

pub(crate) fn render_relation(payload: &Value) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "Target: {}",
        payload["target"].as_str().unwrap_or_default()
    ));
    out.push('\n');
    out.push_str(&format!(
        "Relation: {}",
        payload["relation"].as_str().unwrap_or_default()
    ));
    out.push('\n');
    if let Some(items) = payload.get("items").and_then(Value::as_array) {
        for item in items {
            out.push_str(&format!(
                "- {} ({}, {}, conf={})",
                item["display"].as_str().unwrap_or_default(),
                item["kind"].as_str().unwrap_or_default(),
                item["relation"].as_str().unwrap_or_default(),
                render_number(&item["confidence"]),
            ));
            out.push('\n');
        }
    }
    emit_completeness_signals(payload, &mut out);
    out
}

pub(super) fn render_expand(payload: &Value) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "Target: {} ({})",
        payload["target"]["label"].as_str().unwrap_or_default(),
        payload["target"]["kind"].as_str().unwrap_or_default(),
    ));
    out.push('\n');
    if let Some(path) = opt_str(&payload["target"], "path") {
        out.push_str(&format!("Path: {path}"));
        out.push('\n');
    }
    for label in [
        "parents", "children", "callers", "callees", "docs", "configs",
    ] {
        let Some(items) = payload.get(label).and_then(Value::as_array) else {
            continue;
        };
        if items.is_empty() {
            continue;
        }
        out.push_str(&format!("{}:", capitalize(label)));
        out.push('\n');
        for item in items {
            out.push_str(&format!(
                "- {} ({}, {}, conf={})",
                item["display"].as_str().unwrap_or_default(),
                item["kind"].as_str().unwrap_or_default(),
                item["relation"].as_str().unwrap_or_default(),
                render_number(&item["confidence"]),
            ));
            out.push('\n');
        }
    }
    if let Some(risks) = payload.get("risks").and_then(Value::as_array)
        && !risks.is_empty()
    {
        out.push_str("Risks:");
        out.push('\n');
        for risk in risks {
            out.push_str(&format!("- {}", risk.as_str().unwrap_or_default()));
            out.push('\n');
        }
    }
    emit_completeness_signals(payload, &mut out);
    out
}

pub(super) fn render_overview(payload: &Value, raw_json: &str) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "Repository: {}",
        payload["repo"].as_str().unwrap_or_default()
    ));
    out.push('\n');
    if let Some(signals) = payload.get("signals").and_then(Value::as_object)
        && !signals.is_empty()
    {
        out.push_str("Signals:");
        out.push('\n');
        // Python iterates dict insertion order = the engine's emission
        // order; serde's map is sorted, so recover order from the raw
        // JSON text.
        for name in object_key_order(raw_json, "signals") {
            let Some(signal) = signals.get(&name) else {
                continue;
            };
            out.push_str(&format!(
                "- {}: {} ({})",
                name.replace('_', " "),
                render_number(&signal["score"]),
                signal["level"].as_str().unwrap_or_default(),
            ));
            out.push('\n');
        }
    }
    for label in [
        "code_areas",
        "reference_areas",
        "subareas",
        "overview_docs",
        "key_configs",
        "entrypoints",
        "representative_code_files",
        "representative_docs",
    ] {
        let Some(items) = payload.get(label).and_then(Value::as_array) else {
            continue;
        };
        if items.is_empty() {
            continue;
        }
        out.push_str(&format!("{}:", title_case(label)));
        out.push('\n');
        for item in items {
            out.push_str(&format!("- {}", item.as_str().unwrap_or_default()));
            out.push('\n');
        }
    }
    emit_completeness_signals(payload, &mut out);
    out
}
