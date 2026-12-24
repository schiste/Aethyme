//! Listing the repository, directories and unresolved symbols.

use super::*;

pub(in crate::store::redb::graph_store) fn list_docs_from<D: ReadableDatabase>(
    db: &D,
    limit: usize,
) -> Result<Vec<DocNode>, GraphStoreError> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let txn = db.begin_read()?;
    let t = txn.open_table(DOCS)?;
    let mut out = Vec::new();
    for entry in t.iter()? {
        let (_, value) = entry?;
        out.push(bincode::deserialize::<DocNode>(value.value())?);
    }
    out.sort_by(|left, right| {
        left.path
            .cmp(&right.path)
            .then_with(|| left.id.cmp(&right.id))
    });
    out.truncate(limit);
    Ok(out)
}

pub(in crate::store::redb::graph_store) fn list_configs_from<D: ReadableDatabase>(
    db: &D,
    limit: usize,
) -> Result<Vec<ConfigNode>, GraphStoreError> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let txn = db.begin_read()?;
    let t = txn.open_table(CONFIGS)?;
    let mut out = Vec::new();
    for entry in t.iter()? {
        let (_, value) = entry?;
        let config = bincode::deserialize::<ConfigNode>(value.value())?;
        // Overview inventories count files; addressable keys remain queryable
        // through typed nodes and incoming References.
        if config.value.is_none() {
            out.push(config);
        }
    }
    out.sort_by(|left, right| {
        left.path
            .cmp(&right.path)
            .then_with(|| left.id.cmp(&right.id))
    });
    out.truncate(limit);
    Ok(out)
}

pub(in crate::store::redb::graph_store) fn list_surfaces_from<D: ReadableDatabase>(
    db: &D,
    limit: usize,
) -> Result<Vec<SurfaceNode>, GraphStoreError> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let txn = db.begin_read()?;
    let t = txn.open_table(SURFACES)?;
    let mut out = Vec::new();
    for entry in t.iter()? {
        let (_, value) = entry?;
        out.push(bincode::deserialize::<SurfaceNode>(value.value())?);
    }
    out.sort_by(|left, right| {
        left.file_path
            .cmp(&right.file_path)
            .then_with(|| left.line.cmp(&right.line))
            .then_with(|| left.kind.cmp(&right.kind))
            .then_with(|| left.name.cmp(&right.name))
            .then_with(|| left.id.cmp(&right.id))
    });
    out.truncate(limit);
    Ok(out)
}
