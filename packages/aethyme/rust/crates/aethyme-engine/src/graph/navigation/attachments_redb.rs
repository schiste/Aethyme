//! Symbols in the scope of a change.

use super::*;

pub fn docs_view_redb(
    store: &ReadOnlyGraphStore,
    target: &str,
) -> Result<GraphRelationView, GraphStoreError> {
    relation_view_redb(store, target, RedbGraphRelation::Docs, "docs")
}

pub fn configs_view_redb(
    store: &ReadOnlyGraphStore,
    target: &str,
) -> Result<GraphRelationView, GraphStoreError> {
    relation_view_redb(store, target, RedbGraphRelation::Configs, "configs")
}
