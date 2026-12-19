//! Bound advisory fan-out per status snapshot without enumerating hot pairs.
use super::{ScopeConflictSeverity as Severity, ScopeOverlap, SessionScope, classify, explain};
use std::collections::BTreeMap;

const LIMIT: usize = 64;
type Members<'a> = BTreeMap<i64, &'a SessionScope>;

pub(crate) fn snapshot(scopes: &[SessionScope]) -> (Vec<ScopeOverlap>, Option<serde_json::Value>) {
    if std::env::var("AETHYME_KNOWLEDGE_K5").as_deref() != Ok("1") {
        return (super::detect_scope_overlaps(scopes), None);
    }
    let (details, summary) = indexed(scopes, LIMIT);
    (details, Some(summary))
}

fn indexed(scopes: &[SessionScope], limit: usize) -> (Vec<ScopeOverlap>, serde_json::Value) {
    let mut groups = BTreeMap::<_, Members<'_>>::new();
    let mut members = 0u64;
    let mut released = 0u64;
    for row in scopes {
        if row.released_at.is_some() {
            released += 1;
            continue;
        }
        let target = groups
            .entry((row.value.as_str(), row.kind.as_str()))
            .or_default();
        if let std::collections::btree_map::Entry::Vacant(slot) = target.entry(row.session_id) {
            slot.insert(row);
            members += 1;
        }
    }
    let pairs = groups
        .values()
        .map(|g| {
            let n = g.len() as u64;
            n * (n - 1) / 2
        })
        .sum::<u64>();
    let mut details = Vec::new();
    'severity: for level in [Severity::High, Severity::Medium, Severity::Low] {
        for group in groups.values().filter(|g| g.len() > 1) {
            if details.len() >= limit {
                break 'severity;
            }
            collect(group, level, limit, &mut details);
        }
    }
    let summary = serde_json::json!({
        "schema_version": 1, "scopes_examined": scopes.len(), "memberships": members,
        "released": released, "duplicate_rows": scopes.len() as u64 - members - released,
        "targets": groups.len(), "candidate_pairs": pairs, "shown": details.len(),
        "suppressed": pairs - details.len() as u64, "advisory": true,
        "membership": "active_idle_or_stale", "liveness_verified": false,
        "drilldown": "AETHYME_KNOWLEDGE_K5=0 aethyme broker status --full --json"
    });
    (details, summary)
}

// At most four partitions per target. Skip entire operation combinations
// of the wrong severity and materialise only pairs still needed by the UI.
fn collect(group: &Members<'_>, level: Severity, limit: usize, details: &mut Vec<ScopeOverlap>) {
    let mut by_op = BTreeMap::<_, Vec<&SessionScope>>::new();
    for &row in group.values() {
        by_op.entry(row.operation.as_str()).or_default().push(row);
    }
    for &a in group.values() {
        if details.len() == limit {
            return;
        }
        let mut matches = Vec::new();
        for rows in by_op.values() {
            if classify(a.operation, rows[0].operation) != level {
                continue;
            }
            let start = rows.partition_point(|b| b.session_id <= a.session_id);
            matches.extend(rows[start..].iter().copied().take(limit - details.len()));
        }
        matches.sort_unstable_by_key(|row| row.session_id);
        for b in matches.into_iter().take(limit - details.len()) {
            let (explanation, suggestion) = explain(&a.value, a.operation, b.operation);
            details.push(ScopeOverlap {
                session_a: a.session_id,
                session_b: b.session_id,
                kind: a.kind,
                value: a.value.clone(),
                operation_a: a.operation,
                operation_b: b.operation,
                severity: level,
                explanation,
                suggestion,
            });
        }
    }
}

#[cfg(test)]
mod tests;
