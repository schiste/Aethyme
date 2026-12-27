//! Option values and compact JSON.

use super::*;

// ── Text renderers (ports of the Click / rendering/context_pack.py) ──

pub(super) fn value_reason_line(item: &Value) -> String {
    if let Some(obj) = item.as_object() {
        let value = obj
            .get("value")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| Value::Object(obj.clone()).to_string());
        match obj
            .get("reason")
            .and_then(Value::as_str)
            .filter(|r| !r.is_empty())
        {
            Some(reason) => format!("- {value} ({reason})\n"),
            None => format!("- {value}\n"),
        }
    } else {
        format!("- {}\n", item.as_str().unwrap_or_default())
    }
}

pub(super) fn render_pack_summary(pack: &Value) -> String {
    let mut lines: Vec<String> = vec![format!(
        "Task: {}",
        pack["task"]["raw"].as_str().unwrap_or_default()
    )];
    if let Some(anchors) = pack.get("anchors").and_then(Value::as_array)
        && !anchors.is_empty()
    {
        lines.push("Anchors:".to_string());
        for anchor in anchors {
            lines.push(format!(
                "- {} ({})",
                anchor["id"].as_str().unwrap_or_default(),
                anchor["reason"].as_str().unwrap_or_default(),
            ));
        }
    }
    if let Some(navigation) = pack.get("navigation_order").and_then(Value::as_array)
        && !navigation.is_empty()
    {
        lines.push("Navigation order:".to_string());
        for item in navigation {
            lines.push(format!("- {}", item.as_str().unwrap_or_default()));
        }
    }
    if let Some(risks) = pack.get("risk_flags").and_then(Value::as_array)
        && !risks.is_empty()
    {
        lines.push("High-risk areas:".to_string());
        for risk in risks {
            lines.push(format!(
                "- {} ({}): {}",
                risk["scope"].as_str().unwrap_or_default(),
                risk["area"].as_str().unwrap_or_default(),
                risk["reason"].as_str().unwrap_or_default(),
            ));
        }
    }
    if let Some(confidence) = pack.get("confidence").and_then(Value::as_object) {
        let anchor = confidence.get("anchor_confidence").filter(|v| !v.is_null());
        let scope = confidence.get("scope_confidence").filter(|v| !v.is_null());
        if anchor.is_some() || scope.is_some() {
            let fmt = |v: Option<&Value>| {
                v.map(crate::graph_cli::render_number)
                    .unwrap_or_else(|| "n/a".to_string())
            };
            lines.push(format!(
                "Confidence: anchor={}, scope={}",
                fmt(anchor),
                fmt(scope)
            ));
        }
    }
    if let Some(budget) = pack.get("budget").and_then(Value::as_object) {
        let budget_fields = [
            "max_anchors",
            "max_files",
            "max_snippets",
            "dependency_depth",
            "impact_depth",
            "content_budget",
            "max_content_files",
            "max_lines_per_file",
        ];
        let rendered: Vec<String> = budget_fields
            .iter()
            .filter_map(|field| {
                budget
                    .get(*field)
                    .map(|v| format!("{field}={}", crate::graph_cli::render_number(v)))
            })
            .collect();
        if !rendered.is_empty() {
            lines.push(format!("Caps: {}", rendered.join(", ")));
        }
    }
    let mut capped: Vec<String> = Vec::new();
    if let Some(file_contents) = pack.get("file_contents").and_then(Value::as_array) {
        for file_content in file_contents {
            let Some(obj) = file_content.as_object() else {
                continue;
            };
            let (Some(end_line), Some(total_lines)) = (
                obj.get("end_line").and_then(Value::as_i64),
                obj.get("total_lines").and_then(Value::as_i64),
            ) else {
                continue;
            };
            if total_lines > end_line {
                let path = obj
                    .get("path")
                    .and_then(Value::as_str)
                    .unwrap_or("<unknown>");
                capped.push(format!("{path} ({end_line}/{total_lines} lines)"));
            }
        }
    }
    if !capped.is_empty() {
        lines.push("Truncated content:".to_string());
        for item in capped.iter().take(5) {
            lines.push(format!("- {item}"));
        }
    }
    lines.join("\n")
}

pub(super) fn render_explain(repo: &Path, task_text: &str) -> Result<String, String> {
    let pack: Value =
        serde_json::from_str(&pack_json(repo, task_text)?).map_err(|e| e.to_string())?;
    Ok(render_explain_from_pack(&pack))
}

pub(super) fn render_explain_from_pack(pack: &Value) -> String {
    let summary = &pack["summary"];
    let snapshot = &summary["snapshot"];
    let languages = snapshot
        .get("languages")
        .and_then(Value::as_array)
        .map(|values| {
            values
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ")
        })
        .filter(|joined| !joined.is_empty())
        .unwrap_or_else(|| "unknown".to_string());
    let top_level_dirs = snapshot
        .get("top_level_dirs")
        .and_then(Value::as_array)
        .map(|values| {
            values
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default();
    let count =
        |count_key: &str| -> i64 { summary.get(count_key).and_then(Value::as_i64).unwrap_or(0) };
    let mut lines = vec![
        format!(
            "Task: {}",
            pack["task"]["raw"].as_str().unwrap_or("Explain this repo")
        ),
        format!("Languages: {languages}"),
        format!("Top-level directories: {top_level_dirs}"),
        format!("Files indexed: {}", count("files_count")),
        format!("Functions indexed: {}", count("functions_count")),
        format!("Classes indexed: {}", count("classes_count")),
        format!("Docs indexed: {}", count("docs_count")),
        format!("Configs indexed: {}", count("configs_count")),
    ];

    let overview = &pack["overview"];
    let str_list = |key: &str| -> Vec<String> {
        overview
            .get(key)
            .and_then(Value::as_array)
            .map(|values| {
                values
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    };

    let overview_docs = str_list("overview_docs");
    if let Some(first) = overview_docs.first() {
        lines.push(format!("README: {first}"));
    }
    for (key, heading, cap) in [
        ("code_areas", "Code areas:", 3),
        ("reference_areas", "Reference areas:", 3),
        ("subareas", "Key subareas:", 4),
        ("key_configs", "Key configs:", 3),
        ("entrypoints", "Entrypoints:", 3),
        ("representative_code_files", "Representative code:", 3),
        ("representative_docs", "Representative docs:", 3),
    ] {
        let items = str_list(key);
        if !items.is_empty() {
            lines.push(String::new());
            lines.push(heading.to_string());
            for item in items.iter().take(cap) {
                lines.push(format!("- {item}"));
            }
        }
    }
    if let Some(navigation) = pack.get("navigation_order").and_then(Value::as_array)
        && !navigation.is_empty()
    {
        lines.push(String::new());
        lines.push("Navigation order:".to_string());
        for item in navigation.iter().take(5) {
            lines.push(format!("- {}", item.as_str().unwrap_or_default()));
        }
    }
    lines.join("\n")
}
