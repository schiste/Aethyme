//! Answer candidates and navigation hints taken from graph anchors.

use super::*;

/// Splits anchors into answer candidates and navigation hints.
pub(super) fn anchor_answer_items(
    anchors: &[serde_json::Value],
) -> (Vec<AnswerItem>, Vec<AnswerItem>) {
    let mut nav_hints: Vec<AnswerItem> = Vec::new();
    // Anchors that should land in `answer[]` rather than
    // `navigation_hints[]`. Renamed from `anchor_file_items` on
    // 2026-05-12 when `"symbol"` anchors started being promoted
    // alongside `"file"` anchors. Same merge pass; same downstream
    // handling (kind="anchor"); the `evidence.anchor_kind` field
    // distinguishes which sub-kind produced the item.
    let mut anchor_items: Vec<AnswerItem> = Vec::new();

    for anchor in anchors {
        let kind = anchor.get("kind").and_then(|v| v.as_str()).unwrap_or("");
        let id = anchor.get("id").and_then(|v| v.as_str()).unwrap_or("");
        let file = anchor.get("file").and_then(|v| v.as_str());
        let reason = anchor
            .get("reason")
            .and_then(|v| v.as_str())
            .unwrap_or("anchor match")
            .to_string();
        match kind {
            "file" => {
                let path = file.map(String::from).or_else(|| Some(id.to_string()));
                anchor_items.push(AnswerItem {
                    kind: "anchor".into(),
                    target: id.to_string(),
                    path,
                    status: "candidate".into(),
                    confidence: 0.85,
                    reason,
                    role: "anchor".into(),
                    evidence: serde_json::json!({
                        "source": "task-localize.anchors",
                        "anchor_kind": "file",
                    }),
                });
            }
            "symbol" => {
                // Promote symbol-kind anchors into `answer[]` as
                // first-class candidates (2026-05-12). Pre-fix these
                // landed in `navigation_hints[]` via the `other` arm
                // — agents reading only `answer[]` never saw them,
                // even though symbol-name match is at least as
                // specific as filename match.
                //
                // Confidence 0.80: slightly below file anchors
                // (0.85) to acknowledge that today's `symbol_search`
                // is token-substring-based and can produce noisy
                // matches (e.g. "marks → GrammarKsh"). When the
                // symbol-search ranking gets stricter (a separate
                // follow-up), this can move to 0.85 — one-line
                // change. The intermediate value also lets the
                // trust_policy machinery flag symbol anchors as
                // "candidate but verify" without special-casing.
                //
                // Dedup at merge step (path-based) means symbol
                // anchors for files ALREADY in `answer[]` via
                // text-match are dropped silently. The real impact
                // is on files NOT yet in answer[] — the long tail
                // of graph-derived candidates that text-match
                // missed.
                let path = file.map(String::from);
                anchor_items.push(AnswerItem {
                    kind: "anchor".into(),
                    target: id.to_string(),
                    path,
                    status: "candidate".into(),
                    confidence: 0.80,
                    reason,
                    role: "anchor".into(),
                    evidence: serde_json::json!({
                        "source": "task-localize.anchors",
                        "anchor_kind": "symbol",
                    }),
                });
            }
            "folder" | "area" => {
                nav_hints.push(AnswerItem {
                    kind: "anchor_area".into(),
                    target: id.to_string(),
                    path: file.map(String::from),
                    status: "navigation_only".into(),
                    confidence: 0.6,
                    reason,
                    role: "navigation_anchor".into(),
                    evidence: serde_json::json!({
                        "source": "task-localize.anchors",
                        "anchor_kind": kind,
                    }),
                });
            }
            other if !other.is_empty() => {
                nav_hints.push(AnswerItem {
                    kind: format!("anchor_{other}"),
                    target: id.to_string(),
                    path: file.map(String::from),
                    status: "navigation_only".into(),
                    confidence: 0.55,
                    reason,
                    role: other.to_string(),
                    evidence: serde_json::json!({
                        "source": "task-localize.anchors",
                        "anchor_kind": other,
                    }),
                });
            }
            _ => {}
        }
    }

    (anchor_items, nav_hints)
}
