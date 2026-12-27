//! Reading an activation map.

use super::*;

impl AdjacencyIndex {
    pub(super) fn build(map: &RepositoryMap) -> Self {
        let mut outgoing: HashMap<String, Vec<(String, EdgeKind)>> = HashMap::new();
        let mut incoming: HashMap<String, Vec<(String, EdgeKind)>> = HashMap::new();
        for edge in &map.edges {
            outgoing
                .entry(edge.from.to_string())
                .or_default()
                .push((edge.to.to_string(), edge.kind.clone()));
            incoming
                .entry(edge.to.to_string())
                .or_default()
                .push((edge.from.to_string(), edge.kind.clone()));
        }
        Self { outgoing, incoming }
    }

    pub(super) fn neighbors(&self, node_id: &str) -> Vec<(&str, &EdgeKind)> {
        let mut result = Vec::new();
        if let Some(out) = self.outgoing.get(node_id) {
            for (to, kind) in out {
                result.push((to.as_str(), kind));
            }
        }
        if let Some(inc) = self.incoming.get(node_id) {
            for (from, kind) in inc {
                result.push((from.as_str(), kind));
            }
        }
        result
    }
}
