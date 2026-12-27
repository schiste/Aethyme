//! Blast radius and activation.

use super::*;

pub fn blast_radius(items: &[BlastRadiusItem]) -> String {
    format!(
        "[{}]",
        items
            .iter()
            .map(|item| {
                format!(
                    "{{\"repo\":{},\"id\":{},\"display\":{},\"reason\":{}}}",
                    string(&item.repo),
                    string(&item.id),
                    string(&item.display),
                    string(&item.reason)
                )
            })
            .collect::<Vec<_>>()
            .join(",")
    )
}

pub fn activation_map(map: &ActivationMap) -> String {
    format!(
        "{{\"seed_count\":{},\"total_nodes_visited\":{},\"max_depth_reached\":{},\"activations\":[{}]}}",
        map.seed_count,
        map.total_nodes_visited,
        map.max_depth_reached,
        map.activations
            .iter()
            .map(|node| {
                format!(
                    "{{\"id\":{},\"activation\":{:.4},\"depth\":{},\"source_seed\":{}}}",
                    string(&node.id),
                    node.activation,
                    node.depth,
                    string(&node.source_seed)
                )
            })
            .collect::<Vec<_>>()
            .join(",")
    )
}

pub(super) fn activation_summary(summary: &ActivationSummary) -> String {
    let top = summary
        .top_activated
        .iter()
        .map(|(id, level)| format!("{{\"id\":{},\"activation\":{:.4}}}", string(id), level))
        .collect::<Vec<_>>()
        .join(",");
    format!(
        "{{\"activated_node_count\":{},\"max_depth_reached\":{},\"top_activated\":[{}]}}",
        summary.activated_node_count, summary.max_depth_reached, top,
    )
}
