//! Task anchor and usage-boundary candidates.

use super::*;

pub(in crate::store::redb::graph_store) fn collect_symbol_ids_for_exact_name<
    D: ReadableDatabase,
>(
    db: &D,
    key: &str,
) -> Result<BTreeSet<String>, GraphStoreError> {
    let txn = db.begin_read()?;
    let t = txn.open_multimap_table(SYMBOL_BY_NAME)?;
    let mut ids = BTreeSet::new();
    for row in t.get(key)? {
        ids.insert(row?.value().to_string());
    }
    Ok(ids)
}

pub(in crate::store::redb::graph_store) fn collect_symbol_ids_for_name_prefix<
    D: ReadableDatabase,
>(
    db: &D,
    prefix: &str,
    limit: usize,
) -> Result<BTreeSet<String>, GraphStoreError> {
    if limit == 0 {
        return Ok(BTreeSet::new());
    }
    let txn = db.begin_read()?;
    let t = txn.open_multimap_table(SYMBOL_BY_NAME)?;
    let end = prefix_end(prefix);
    let mut ids = BTreeSet::new();
    for entry in t.range(prefix..end.as_str())? {
        let (key, values) = entry?;
        if !key.value().starts_with(prefix) {
            continue;
        }
        for value in values {
            ids.insert(value?.value().to_string());
            if ids.len() >= limit {
                return Ok(ids);
            }
        }
    }
    Ok(ids)
}

pub(in crate::store::redb::graph_store) fn stem_prefix(token: &str) -> Option<String> {
    if token.len() < MIN_STEM_LEN {
        return None;
    }
    Some(token.chars().take(MIN_STEM_LEN).collect())
}
