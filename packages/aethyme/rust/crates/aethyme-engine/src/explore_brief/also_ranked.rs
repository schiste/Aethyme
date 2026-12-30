//! The ranked files a brief does not print.

use std::collections::HashSet;

use serde_json::Value;

/// Every other ranked file, best first: those with a hint and the span it
/// points to, then the ones listed by path only. Two printed spans hold the
/// file asked for less than half of the time; the agent that sees the other
/// names opens the right one instead of searching again.
pub(super) fn also_ranked(answer: &Value, printed: &[&str]) -> Vec<String> {
    let items = |key| {
        answer
            .get(key)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
    };
    let hints = items("answer").chain(items("navigation_hints"));
    let hinted = hints.filter_map(|item| Some((item.get("path")?.as_str()?, span(item))));
    let listed = items("more_files").filter_map(|path| Some((path.as_str()?, String::new())));
    let mut seen = printed.iter().copied().collect::<HashSet<_>>();
    hinted
        .chain(listed)
        .filter(|(path, _)| seen.insert(path))
        .map(|(path, span)| format!("  {path}{span}"))
        .collect()
}

/// The documentation passages: each path and the line that names it.
pub(super) fn documents(answer: &Value) -> Vec<(&str, String)> {
    let passages = answer.get("documents").and_then(Value::as_array);
    let named = |at| {
        let path = Value::get(at, "path")?.as_str()?;
        Some((path, format!("  {path}{}", lines(at))))
    };
    passages.into_iter().flatten().filter_map(named).collect()
}

fn span(item: &Value) -> String {
    item.pointer("/evidence/line_refs/0")
        .map(lines)
        .unwrap_or_default()
}

fn lines(at: &Value) -> String {
    let line = |key| at.get(key).and_then(Value::as_u64);
    match (line("line"), line("end_line")) {
        (Some(start), Some(end)) if end > start => format!(":{start}-{end}"),
        (Some(start), _) => format!(":{start}"),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_other_files_are_listed_once_in_rank_order() {
        let answer = serde_json::json!({
            "answer": [{"path": "a.rs"}],
            "navigation_hints": [
                {"path": "b.rs", "evidence": {"line_refs": [{"line": 4, "end_line": 9}]}},
                {"path": "c.rs", "evidence": {"line_refs": [{"line": 7}]}},
                {"target": "a hint without a file"},
            ],
            "more_files": ["d.rs", "b.rs"],
        });
        assert_eq!(
            also_ranked(&answer, &["a.rs"]),
            ["  b.rs:4-9", "  c.rs:7", "  d.rs"]
        );
        assert!(also_ranked(&serde_json::json!({}), &[]).is_empty());

        let answer = serde_json::json!({
            "documents": [{"path": "docs/a.md", "line": 3, "end_line": 8}],
        });
        let expected = ("docs/a.md", "  docs/a.md:3-8".to_string());
        assert_eq!(documents(&answer), [expected]);
    }
}
