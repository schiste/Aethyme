//! Symbols in the scope of a change.

use super::*;

pub(super) fn risks_for_anchors(map: &RepositoryMap, anchors: &[Anchor]) -> Vec<String> {
    let mut risks = Vec::new();
    for anchor in anchors {
        for risk in risks_for_target(map, &anchor.id) {
            if !risks.contains(&risk) {
                risks.push(risk);
            }
        }
    }
    risks
}

pub(super) fn risks_for_redb_anchors(
    store: &ReadOnlyGraphStore,
    anchors: &[Anchor],
) -> Result<Vec<String>, GraphStoreError> {
    let mut risks = Vec::new();
    for anchor in anchors {
        if matches!(anchor.kind, AnchorKind::Folder) {
            continue;
        }
        for risk in store.risk_for_node_or_path(&anchor.id)? {
            let risk = risk_string(&risk);
            if !risks.contains(&risk) {
                risks.push(risk);
            }
        }
    }
    risks.sort();
    risks.dedup();
    Ok(risks)
}

pub(super) fn risks_for_target(map: &RepositoryMap, target: &str) -> Vec<String> {
    let ids = map.matching_target_ids(target);
    let mut risks = map
        .risk_flags
        .iter()
        .filter(|risk| ids.iter().any(|id| risk_matches_id(map, &risk.scope, id)))
        .map(risk_string)
        .collect::<Vec<_>>();
    risks.sort();
    risks.dedup();
    risks
}

pub(super) fn risks_for_redb_target(
    store: &ReadOnlyGraphStore,
    target: &str,
) -> Result<Vec<String>, GraphStoreError> {
    let Some(id) = resolved_redb_target_id(store, target)? else {
        return Ok(Vec::new());
    };
    let mut risks = store
        .risk_for_node_or_path(&id)?
        .iter()
        .map(risk_string)
        .collect::<Vec<_>>();
    risks.sort();
    risks.dedup();
    Ok(risks)
}
