//! Symbols in the scope of a change.

use super::*;

pub fn callers_view(map: &RepositoryMap, target: &str) -> GraphRelationView {
    relation_view(map, target, "callers", |kind, _from, to, seed| {
        matches!(kind, EdgeKind::Calls) && to == seed
    })
}

pub fn callees_view(map: &RepositoryMap, target: &str) -> GraphRelationView {
    relation_view(map, target, "callees", |kind, from, _to, seed| {
        matches!(kind, EdgeKind::Calls) && from == seed
    })
}
