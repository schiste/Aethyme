//! Navigation hints that are not answers: areas in scope and filename matches.

use super::*;

/// Appends area and filename hints that no answer or hint already covers.
pub(super) fn append_navigation_hints(
    nav_hints: &mut Vec<AnswerItem>,
    answers: &[AnswerItem],
    in_scope_areas: &[String],
    filename_items: &[AnswerItem],
) {
    for area in in_scope_areas {
        if nav_hints.iter().any(|h| h.target == *area) {
            continue;
        }
        nav_hints.push(AnswerItem {
            kind: "in_scope_area".into(),
            target: area.clone(),
            path: None,
            status: "navigation_only".into(),
            confidence: 0.5,
            reason: "In-scope area suggested by graph navigation".into(),
            role: "navigation_area".into(),
            evidence: serde_json::json!({
                "source": "task-localize.scope",
            }),
        });
    }

    // Filename-token matches: navigation hints, NOT answers. The
    // contract is "look here next" rather than "this IS the answer".
    // Skip files that already appear in answer[] (those have stronger
    // evidence and the agent has them in context already).
    for item in filename_items {
        if nav_hints
            .iter()
            .any(|h| h.path.as_deref() == item.path.as_deref())
        {
            continue;
        }
        if answers
            .iter()
            .any(|a| a.path.as_deref() == item.path.as_deref())
        {
            continue;
        }
        nav_hints.push(item.clone());
    }
}
