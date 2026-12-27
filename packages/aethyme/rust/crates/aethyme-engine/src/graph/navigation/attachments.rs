//! Symbols in the scope of a change.

use super::*;

pub fn docs_view(map: &RepositoryMap, target: &str) -> GraphRelationView {
    relation_view(map, target, "docs", |kind, from, to, seed| {
        matches!(kind, EdgeKind::Documents) && (from == seed || to == seed)
    })
}

pub fn configs_view(map: &RepositoryMap, target: &str) -> GraphRelationView {
    let value_ids = map
        .configs
        .iter()
        .filter(|config| config.value.is_some())
        .map(|config| config.id.as_str())
        .collect::<std::collections::BTreeSet<_>>();
    relation_view(map, target, "configs", |kind, from, to, seed| {
        (matches!(kind, EdgeKind::Configures | EdgeKind::EntrypointFor)
            && (from == seed || to == seed))
            || (matches!(kind, EdgeKind::References) && to == seed && value_ids.contains(from))
    })
}
