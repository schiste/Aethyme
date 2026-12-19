use super::*;
use crate::types::{ScopeKind, ScopeOperation::*, ScopeSource};

fn row(i: i64, target: i64) -> SessionScope {
    SessionScope {
        id: i,
        session_id: i,
        kind: ScopeKind::Symbol,
        value: target.to_string(),
        operation: [Remove, Unknown, Replace, Extend][i as usize % 4],
        source: ScopeSource::Declared,
        created_at: 1,
        released_at: None,
    }
}

#[test]
fn prefix_matches_reference_including_duplicates_releases_and_unknowns() {
    let mut rows: Vec<_> = (0..35).rev().map(|i| row(i, i % 3)).collect();
    rows.push(row(18, 0));
    rows[0].released_at = Some(2);
    let all = super::super::detect_scope_overlaps(&rows);
    for cap in [0, 1, 6, 64, 200] {
        let (shown, stats) = indexed(&rows, cap);
        assert_eq!(shown, &all[..all.len().min(cap)]);
        assert_eq!(stats["candidate_pairs"], all.len());
        assert_eq!(stats["duplicate_rows"], 1);
        assert_eq!(stats["released"], 1);
    }
}

#[test]
fn disjoint_shared_and_hot_thousand() {
    for (width, pairs) in [(1, 499500u64), (10, 49500), (1000, 0)] {
        let rows: Vec<_> = (0..1000).map(|i| row(i, i % width)).collect();
        let (shown, stats) = indexed(&rows, LIMIT);
        assert_eq!(stats["candidate_pairs"], pairs);
        assert_eq!(shown.len(), (pairs as usize).min(LIMIT));
        assert_eq!(stats["suppressed"], pairs - shown.len() as u64);
    }
}

#[test]
fn reconnect_and_rare_high_severity_outrank_hot_extensions() {
    let mut rows: Vec<_> = (0..1000).map(|i| row(i * 4 + 3, 0)).collect();
    rows.extend([row(4000, 1), row(4001, 1)]);
    assert_eq!(indexed(&rows, 1).0[0].session_a, 4000);
    rows[1000].released_at = Some(2);
    assert_eq!(indexed(&rows, 1).0[0].severity, Severity::Low);
    rows.push(row(4004, 1));
    assert_eq!(indexed(&rows, 1).0[0].session_b, 4004);
}
