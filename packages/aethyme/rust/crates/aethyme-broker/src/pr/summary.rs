//! Reading the pull request summary from `gh` JSON.

use super::*;

pub(super) fn pr_summary(value: &Value) -> PrSummary {
    PrSummary {
        number: i64_value(value, "number").unwrap_or_default(),
        title: str_value(value, "title").unwrap_or_default().to_string(),
        url: str_value(value, "url").map(str::to_string),
        head_branch: str_value(value, "headRefName")
            .unwrap_or_default()
            .to_string(),
        head_oid: str_value(value, "headRefOid").map(str::to_string),
        base_branch: str_value(value, "baseRefName")
            .unwrap_or_default()
            .to_string(),
        is_draft: value
            .get("isDraft")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        review_decision: str_value(value, "reviewDecision").map(str::to_string),
        updated_at: str_value(value, "updatedAt").map(str::to_string),
    }
}

pub(super) fn marker_from_body(body: &str) -> PrMarker {
    let lower = body.to_lowercase();
    if body.contains('\u{1f44d}') || lower.contains(":+1:") || lower.contains(":thumbsup:") {
        PrMarker::ThumbsUp
    } else if body.contains('\u{1f440}') || lower.contains(":eyes:") {
        PrMarker::Looking
    } else {
        PrMarker::None
    }
}
