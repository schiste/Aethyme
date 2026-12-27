//! Children, parents, docs and configs.

use super::*;

pub(in crate::store::redb::graph_store) fn children_from<D: ReadableDatabase>(
    db: &D,
    id: &str,
    kind_filter: Option<StoredNodeKind>,
) -> Result<Vec<NodeDisplay>, GraphStoreError> {
    Ok(
        relation_items_from(db, id, GraphRelation::Children, kind_filter)?
            .into_iter()
            .map(|item| item.node)
            .collect(),
    )
}

pub(in crate::store::redb::graph_store) fn parents_from<D: ReadableDatabase>(
    db: &D,
    id: &str,
    kind_filter: Option<StoredNodeKind>,
) -> Result<Vec<NodeDisplay>, GraphStoreError> {
    Ok(
        relation_items_from(db, id, GraphRelation::Parents, kind_filter)?
            .into_iter()
            .map(|item| item.node)
            .collect(),
    )
}

pub(in crate::store::redb::graph_store) fn docs_for_from<D: ReadableDatabase>(
    db: &D,
    id: &str,
) -> Result<Vec<DocNode>, GraphStoreError> {
    let ids = relation_items_from(db, id, GraphRelation::Docs, Some(StoredNodeKind::Doc))?
        .into_iter()
        .map(|item| item.node.id)
        .collect::<Vec<_>>();
    let txn = db.begin_read()?;
    let mut docs = Vec::new();
    for id in ids {
        if let Some(doc) = read_table_node::<DocNode>(&txn, DOCS, &id)? {
            docs.push(doc);
        }
    }
    docs.sort();
    docs.dedup();
    Ok(docs)
}

pub(in crate::store::redb::graph_store) fn configs_for_from<D: ReadableDatabase>(
    db: &D,
    id: &str,
) -> Result<Vec<ConfigNode>, GraphStoreError> {
    let ids = relation_items_from(db, id, GraphRelation::Configs, Some(StoredNodeKind::Config))?
        .into_iter()
        .map(|item| item.node.id)
        .collect::<Vec<_>>();
    let txn = db.begin_read()?;
    let mut configs = Vec::new();
    for id in ids {
        if let Some(config) = read_table_node::<ConfigNode>(&txn, CONFIGS, &id)? {
            configs.push(config);
        }
    }
    configs.sort();
    configs.dedup();
    Ok(configs)
}
