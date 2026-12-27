//! Symbols in the scope of a change.

use super::*;

pub fn children_view(map: &RepositoryMap, target: &str) -> GraphRelationView {
    relation_view(map, target, "children", |kind, from, to, seed| {
        matches!(kind, EdgeKind::Contains | EdgeKind::Defines) && from == seed && from != to
    })
}

pub fn parents_view(map: &RepositoryMap, target: &str) -> GraphRelationView {
    relation_view(map, target, "parents", |kind, from, to, seed| {
        matches!(
            kind,
            EdgeKind::Contains | EdgeKind::Defines | EdgeKind::BelongsTo
        ) && to == seed
            && from != to
    })
}
