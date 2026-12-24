//! Symbols in the scope of a change.

use super::*;

pub fn callers_view_redb(
    store: &ReadOnlyGraphStore,
    target: &str,
) -> Result<GraphRelationView, GraphStoreError> {
    relation_view_redb(store, target, RedbGraphRelation::Callers, "callers")
}

pub fn callees_view_redb(
    store: &ReadOnlyGraphStore,
    target: &str,
) -> Result<GraphRelationView, GraphStoreError> {
    relation_view_redb(store, target, RedbGraphRelation::Callees, "callees")
}
