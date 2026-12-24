//! What a node is shown as.

use super::*;

pub(in crate::store::redb::graph_store) fn read_table_node<T: for<'de> Deserialize<'de>>(
    txn: &ReadTransaction,
    table: TableDefinition<&str, &[u8]>,
    id: &str,
) -> Result<Option<T>, GraphStoreError> {
    let t = txn.open_table(table)?;
    let Some(value) = t.get(id)? else {
        return Ok(None);
    };
    Ok(Some(bincode::deserialize(value.value())?))
}

pub(in crate::store::redb::graph_store) fn get_node_in_txn(
    txn: &ReadTransaction,
    id: &str,
) -> Result<Option<StoredNode>, GraphStoreError> {
    let Some(kind) = node_kind_from_id(id) else {
        return Ok(None);
    };
    match kind {
        StoredNodeKind::Repository => {
            Ok(read_table_node::<RepositoryNode>(txn, REPOSITORIES, id)?
                .map(StoredNode::Repository))
        }
        StoredNodeKind::Directory => {
            Ok(read_table_node::<DirectoryNode>(txn, DIRECTORIES, id)?.map(StoredNode::Directory))
        }
        StoredNodeKind::File => {
            Ok(read_table_node::<FileNode>(txn, FILES, id)?.map(StoredNode::File))
        }
        StoredNodeKind::Area => {
            Ok(read_table_node::<AreaNode>(txn, AREAS, id)?.map(StoredNode::Area))
        }
        StoredNodeKind::Function => {
            Ok(read_table_node::<FunctionNode>(txn, FUNCTIONS, id)?.map(StoredNode::Function))
        }
        StoredNodeKind::Class => {
            Ok(read_table_node::<ClassNode>(txn, CLASSES, id)?.map(StoredNode::Class))
        }
        StoredNodeKind::Doc => Ok(read_table_node::<DocNode>(txn, DOCS, id)?.map(StoredNode::Doc)),
        StoredNodeKind::Config => {
            Ok(read_table_node::<ConfigNode>(txn, CONFIGS, id)?.map(StoredNode::Config))
        }
        StoredNodeKind::BehaviorTestSurface
        | StoredNodeKind::CliSurface
        | StoredNodeKind::CredentialOperation
        | StoredNodeKind::JobSurface
        | StoredNodeKind::MiddlewareInstallation
        | StoredNodeKind::ProxySurface
        | StoredNodeKind::QueueSurface
        | StoredNodeKind::RouteSurface
        | StoredNodeKind::WebhookSurface
        | StoredNodeKind::WorkerSurface => {
            Ok(read_table_node::<SurfaceNode>(txn, SURFACES, id)?.map(StoredNode::Surface))
        }
        StoredNodeKind::Unresolved => {
            Ok(read_table_node::<UnresolvedNode>(txn, UNRESOLVED, id)?.map(StoredNode::Unresolved))
        }
    }
}

pub(in crate::store::redb::graph_store) fn get_node_from<D: ReadableDatabase>(
    db: &D,
    id: &str,
) -> Result<Option<StoredNode>, GraphStoreError> {
    let txn = db.begin_read()?;
    get_node_in_txn(&txn, id)
}

pub(in crate::store::redb::graph_store) fn get_nodes_from<D: ReadableDatabase, S: AsRef<str>>(
    db: &D,
    ids: &[S],
) -> Result<Vec<StoredNode>, GraphStoreError> {
    let txn = db.begin_read()?;
    let mut out = Vec::new();
    for id in ids {
        if let Some(node) = get_node_in_txn(&txn, id.as_ref())? {
            out.push(node);
        }
    }
    Ok(out)
}
