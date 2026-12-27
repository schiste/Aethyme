//! Children, parents, docs and configs.

use super::*;

pub(in crate::store::redb::graph_store) fn relation_specs(
    relation: GraphRelation,
) -> Vec<(NeighborDirection, Vec<EdgeKind>)> {
    match relation {
        GraphRelation::Children => vec![(
            NeighborDirection::Outgoing,
            vec![
                EdgeKind::Contains,
                EdgeKind::Defines,
                EdgeKind::Authorizes,
                EdgeKind::Exposes,
                EdgeKind::ForwardsTo,
                EdgeKind::InstallsMiddleware,
                EdgeKind::IssuesCredential,
                EdgeKind::StoresCredential,
                EdgeKind::UsesCredential,
                EdgeKind::ValidatesCredential,
                EdgeKind::RewritesHeader,
                EdgeKind::TestedBy,
            ],
        )],
        GraphRelation::Parents => vec![(
            NeighborDirection::Incoming,
            vec![
                EdgeKind::Contains,
                EdgeKind::Defines,
                EdgeKind::BelongsTo,
                EdgeKind::Authorizes,
                EdgeKind::Exposes,
                EdgeKind::ForwardsTo,
                EdgeKind::InstallsMiddleware,
                EdgeKind::IssuesCredential,
                EdgeKind::StoresCredential,
                EdgeKind::UsesCredential,
                EdgeKind::ValidatesCredential,
                EdgeKind::RewritesHeader,
                EdgeKind::TestedBy,
            ],
        )],
        GraphRelation::Callers => vec![(NeighborDirection::Incoming, vec![EdgeKind::Calls])],
        GraphRelation::Callees => vec![(NeighborDirection::Outgoing, vec![EdgeKind::Calls])],
        GraphRelation::Docs => vec![
            (NeighborDirection::Outgoing, vec![EdgeKind::Documents]),
            (NeighborDirection::Incoming, vec![EdgeKind::Documents]),
        ],
        GraphRelation::Configs => vec![
            (
                NeighborDirection::Outgoing,
                vec![EdgeKind::Configures, EdgeKind::EntrypointFor],
            ),
            (
                NeighborDirection::Incoming,
                // ConfigValue references are explicit qualified symbol links,
                // not a claim that the symbol reads this value at runtime.
                vec![
                    EdgeKind::Configures,
                    EdgeKind::EntrypointFor,
                    EdgeKind::References,
                ],
            ),
        ],
        GraphRelation::Imports => vec![(NeighborDirection::Outgoing, vec![EdgeKind::Imports])],
        GraphRelation::Importers => vec![(NeighborDirection::Incoming, vec![EdgeKind::Imports])],
        GraphRelation::References => vec![
            (
                NeighborDirection::Outgoing,
                vec![
                    EdgeKind::References,
                    EdgeKind::Authorizes,
                    EdgeKind::Exposes,
                    EdgeKind::ForwardsTo,
                    EdgeKind::InstallsMiddleware,
                    EdgeKind::IssuesCredential,
                    EdgeKind::RewritesHeader,
                    EdgeKind::StoresCredential,
                    EdgeKind::TestedBy,
                    EdgeKind::Tests,
                    EdgeKind::UsesCredential,
                    EdgeKind::ValidatesCredential,
                ],
            ),
            (
                NeighborDirection::Incoming,
                vec![
                    EdgeKind::References,
                    EdgeKind::Authorizes,
                    EdgeKind::Exposes,
                    EdgeKind::ForwardsTo,
                    EdgeKind::InstallsMiddleware,
                    EdgeKind::IssuesCredential,
                    EdgeKind::RewritesHeader,
                    EdgeKind::StoresCredential,
                    EdgeKind::TestedBy,
                    EdgeKind::Tests,
                    EdgeKind::UsesCredential,
                    EdgeKind::ValidatesCredential,
                ],
            ),
        ],
    }
}

pub(in crate::store::redb::graph_store) fn relation_items_from<D: ReadableDatabase>(
    db: &D,
    id: &str,
    relation: GraphRelation,
    kind_filter: Option<StoredNodeKind>,
) -> Result<Vec<RedbRelationItem>, GraphStoreError> {
    let mut adjacency = Vec::new();
    for (direction, kinds) in relation_specs(relation) {
        for kind in kinds {
            adjacency.extend(neighbors_from(db, id, direction, Some(kind))?);
        }
    }
    let txn = db.begin_read()?;
    let mut items = Vec::new();
    for edge in adjacency {
        let Some(node) = display_from_id_in_txn(&txn, edge.other.as_str())? else {
            continue;
        };
        if relation == GraphRelation::Configs && edge.kind == EdgeKind::References {
            let Some(config) = read_table_node::<ConfigNode>(&txn, CONFIGS, &node.id)? else {
                continue;
            };
            if config.value.is_none() {
                continue;
            }
        }
        if let Some(expected) = kind_filter
            && node.kind != expected
        {
            continue;
        }
        items.push(RedbRelationItem {
            relation: edge_kind_label(&edge.kind).to_string(),
            edge_kind: edge.kind,
            confidence: edge.confidence,
            source: edge.source.to_string(),
            node,
        });
    }
    items.sort_by(|left, right| {
        left.node
            .display
            .cmp(&right.node.display)
            .then_with(|| left.node.kind.cmp(&right.node.kind))
            .then_with(|| left.node.id.cmp(&right.node.id))
            .then_with(|| left.edge_kind.cmp(&right.edge_kind))
    });
    items.dedup();
    Ok(items)
}

pub(in crate::store::redb::graph_store) fn relation_view_from<D: ReadableDatabase>(
    db: &D,
    id: &str,
    relation: GraphRelation,
) -> Result<RedbRelationView, GraphStoreError> {
    Ok(RedbRelationView {
        target: node_display_from(db, id)?,
        relation,
        items: relation_items_from(db, id, relation, None)?,
    })
}
