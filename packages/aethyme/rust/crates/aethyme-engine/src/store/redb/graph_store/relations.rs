//! Path-scoped reads, adjacency, relation views, and doc/config links.

use super::*;

pub(super) use crate::model::edge::edge_kind_label;

mod families;
mod neighbors;
mod paths;
mod resolution;
mod under_path;
mod views;
pub(super) use families::{children_from, configs_for_from, docs_for_from, parents_from};
pub(super) use neighbors::{edges_by_kind_limited_from, neighbors_from, neighbors_limited_from};
pub(super) use paths::{ids_under_path_from, ids_under_path_limited_from, prefix_end, sort_nodes};
use resolution::exact_path_ids_from;
pub(super) use resolution::resolve_file_path_from;
pub(super) use under_path::{
    function_ids_for_path_from, functions_under_path_from, node_ids_for_path_from,
    nodes_under_path_from,
};
#[cfg(test)]
use views::relation_specs;
pub(super) use views::{relation_items_from, relation_view_from};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_relationships_do_not_create_structural_ancestry() {
        // A test exercising a target is a semantic relationship. It does not
        // make either function contain or define the other function.
        for relation in [GraphRelation::Children, GraphRelation::Parents] {
            assert!(
                relation_specs(relation)
                    .iter()
                    .all(|(_, kinds)| !kinds.contains(&EdgeKind::Tests)),
                "test relationships must not become structural parents or children"
            );
        }
        let references = relation_specs(GraphRelation::References);
        assert_eq!(references.len(), 2);
        assert!(
            references
                .iter()
                .all(|(_, kinds)| kinds.contains(&EdgeKind::Tests))
        );
        assert!(matches!(references[0].0, NeighborDirection::Outgoing));
        assert!(matches!(references[1].0, NeighborDirection::Incoming));
    }
}
