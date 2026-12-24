//! Symbols in the scope of a change.

use super::*;

pub fn children_view_redb(
    store: &ReadOnlyGraphStore,
    target: &str,
) -> Result<GraphRelationView, GraphStoreError> {
    relation_view_redb(store, target, RedbGraphRelation::Children, "children")
}

pub fn parents_view_redb(
    store: &ReadOnlyGraphStore,
    target: &str,
) -> Result<GraphRelationView, GraphStoreError> {
    relation_view_redb(store, target, RedbGraphRelation::Parents, "parents")
}
