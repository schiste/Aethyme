//! Listing the repository, directories and unresolved symbols.

use super::*;

pub(in crate::store::redb::graph_store) fn risk_key_candidates(path: &str) -> BTreeSet<String> {
    let mut keys = BTreeSet::new();
    let trimmed = path.trim_matches('/');
    if trimmed.is_empty() {
        return keys;
    }
    keys.insert(trimmed.to_string());
    keys.insert(format!("{trimmed}/"));
    let mut current = trimmed;
    while let Some((parent, _)) = current.rsplit_once('/') {
        keys.insert(parent.to_string());
        keys.insert(format!("{parent}/"));
        current = parent;
    }
    keys
}

pub(in crate::store::redb::graph_store) fn risk_path_from<D: ReadableDatabase>(
    db: &D,
    id_or_path: &str,
) -> Result<String, GraphStoreError> {
    let txn = db.begin_read()?;
    if let Some(node) = get_node_in_txn(&txn, id_or_path)? {
        return Ok(path_from_node(&node).unwrap_or_else(|| id_or_path.to_string()));
    }
    Ok(id_or_path.to_string())
}

pub(in crate::store::redb::graph_store) fn risks_for_node_or_path_from<D: ReadableDatabase>(
    db: &D,
    id_or_path: &str,
) -> Result<Vec<RiskFlag>, GraphStoreError> {
    let path = risk_path_from(db, id_or_path)?;
    let txn = db.begin_read()?;
    let t = txn.open_multimap_table(RISK_FLAGS)?;
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for key in risk_key_candidates(&path) {
        for row in t.get(key.as_str())? {
            let risk: RiskFlag = bincode::deserialize(row?.value())?;
            if seen.insert((risk.scope.clone(), risk.reason.clone())) {
                out.push(risk);
            }
        }
    }
    let prefix = path.trim_matches('/');
    if !prefix.is_empty() {
        let end = prefix_end(prefix);
        for entry in t.range(prefix..end.as_str())? {
            let (key, values) = entry?;
            if !key.value().starts_with(prefix) {
                continue;
            }
            for value in values {
                let risk: RiskFlag = bincode::deserialize(value?.value())?;
                if seen.insert((risk.scope.clone(), risk.reason.clone())) {
                    out.push(risk);
                }
            }
            if out.len() >= 50 {
                break;
            }
        }
    }
    out.sort_by(|left, right| {
        right
            .level
            .cmp(&left.level)
            .then_with(|| left.scope.cmp(&right.scope))
            .then_with(|| left.reason.cmp(&right.reason))
    });
    out.truncate(50);
    Ok(out)
}

pub(in crate::store::redb::graph_store) fn repo_metadata_from<D: ReadableDatabase>(
    db: &D,
) -> Result<Option<RepoMetadata>, GraphStoreError> {
    let txn = db.begin_read()?;
    let t = txn.open_table(META)?;
    let Some(value) = t.get(META_KEY_REPO_METADATA)? else {
        return Ok(None);
    };
    let meta: RepoMetadata = bincode::deserialize(value.value())?;
    Ok(Some(meta))
}
