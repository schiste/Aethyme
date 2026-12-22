//! Only counters cross the request boundary. Never copy text, paths or node IDs.
use serde_json::{Value, json};
use std::cell::Cell;
use std::collections::BTreeSet;

thread_local! {
    static STAGES: Cell<Option<Value>> = const { Cell::new(None) };
}

/// Called once per ranked list, bounded to one frame per thread.
pub(crate) fn ranked(
    visible: usize,
    matched: usize,
    linked: usize,
    truncated: bool,
    rows: &[Value],
    over_bytes: usize,
    over_limit: usize,
) {
    if !crate::phase_spans::coverage::enabled() {
        return;
    }
    STAGES.set(Some(json!({
        "visible":visible, "text_matches":matched, "linked_candidates":linked,
        "traversal_truncated":truncated,"ranked":rows.len(),
        "rank_byte_drops":over_bytes,"rank_limit_drops":over_limit,
        "relation_results":rows.iter().filter(|r| r["basis"]=="relation").count()
    })));
}

pub fn take() -> Option<Value> {
    STAGES.take()
}

pub fn projection(rows: &[Value]) -> Value {
    let path_slots = rows
        .iter()
        .filter_map(|row| row["path"].as_str())
        .filter(|p| !p.is_empty());
    let unique = path_slots.clone().collect::<BTreeSet<_>>().len();
    json!({
        "distinct_paths":unique,"repeated_path_slots":path_slots.count()-unique,
        "abridged":rows.iter().filter(|row|row["abridged"]==true).count(),
        "located":rows.iter().filter(|row|row["start_line"].as_u64().is_some_and(|s|s>0 && row["end_line"].as_u64().is_some_and(|e|e>=s))).count(),
        "moved":rows.iter().filter(|row|row["source_check"]=="moved").count(),
        "changed":rows.iter().filter(|row|row["source_check"]=="changed").count(),
        "excerpt_bytes":rows.iter().filter_map(|row|row["excerpt"].as_str()).map(str::len).sum::<usize>()
    })
}

#[test]
fn projection_has_no_content_and_counts_only_known_paths() {
    let rows = [
        json!({"path":"secret","excerpt":"é","source_check":"moved","start_line":1,"end_line":2}),
        json!({"path":"secret","abridged":true}),
        json!({"path":null,"id":"private"}),
    ];
    assert_eq!(
        projection(&rows),
        json!({"distinct_paths":1,"repeated_path_slots":1,"abridged":1,"located":1,"moved":1,"changed":0,"excerpt_bytes":2})
    );
}
