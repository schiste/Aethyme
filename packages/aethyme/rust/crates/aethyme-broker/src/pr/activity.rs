//! Comments and reviews, and the fingerprint over them.

use super::*;

pub(super) fn activity_items(value: &Value, field: &str, kind: &str) -> Vec<PrActivityItem> {
    value
        .get(field)
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .map(|item| PrActivityItem {
            kind: kind.to_string(),
            id: activity_id(item),
            author: author_login(item),
            state: str_value(item, "state").map(str::to_string),
            body_preview: str_value(item, "body").and_then(preview),
            url: str_value(item, "url").map(str::to_string),
            updated_at: str_value(item, "updatedAt")
                .or_else(|| str_value(item, "submittedAt"))
                .or_else(|| str_value(item, "createdAt"))
                .map(str::to_string),
        })
        .collect()
}

fn activity_id(value: &Value) -> String {
    str_value(value, "id")
        .map(str::to_string)
        .or_else(|| i64_value(value, "databaseId").map(|id| id.to_string()))
        .or_else(|| i64_value(value, "number").map(|id| id.to_string()))
        .unwrap_or_else(|| "-".into())
}

pub(super) fn activity_fingerprint(
    comments: &[PrActivityItem],
    reviews: &[PrActivityItem],
    checks: &[PrCheckRun],
) -> String {
    let mut parts = Vec::new();
    for item in comments.iter().chain(reviews) {
        parts.push(format!(
            "{}:{}:{}:{}",
            item.kind,
            item.id,
            item.updated_at.as_deref().unwrap_or("-"),
            item.state.as_deref().unwrap_or("-")
        ));
    }
    for check in checks {
        parts.push(format!(
            "check:{}:{}:{}",
            check.name,
            check.status.as_deref().unwrap_or("-"),
            check.conclusion.as_deref().unwrap_or("-")
        ));
    }
    parts.sort();
    stable_hash_hex(&parts.join("\n"))
}

fn stable_hash_hex(text: &str) -> String {
    let mut hash = 0xcbf29ce484222325_u64;
    for byte in text.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}
