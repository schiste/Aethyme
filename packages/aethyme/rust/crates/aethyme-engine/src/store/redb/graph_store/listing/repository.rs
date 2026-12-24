//! Listing the repository, directories and unresolved symbols.

use super::*;

pub(in crate::store::redb::graph_store) fn read_repository_from<D: ReadableDatabase>(
    db: &D,
) -> Result<Option<RepositoryNode>, GraphStoreError> {
    let txn = db.begin_read()?;
    let t = txn.open_table(REPOSITORIES)?;
    let mut out = Vec::new();
    for entry in t.iter()? {
        let (_, value) = entry?;
        out.push(bincode::deserialize::<RepositoryNode>(value.value())?);
    }
    out.sort_by(|left, right| left.id.cmp(&right.id));
    Ok(out.into_iter().next())
}

pub(in crate::store::redb::graph_store) fn list_directories_from<D: ReadableDatabase>(
    db: &D,
    limit: usize,
) -> Result<Vec<DirectoryNode>, GraphStoreError> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let txn = db.begin_read()?;
    let t = txn.open_table(DIRECTORIES)?;
    let mut out = Vec::new();
    for entry in t.iter()? {
        let (_, value) = entry?;
        out.push(bincode::deserialize::<DirectoryNode>(value.value())?);
    }
    out.sort_by(|left, right| {
        left.path
            .cmp(&right.path)
            .then_with(|| left.id.cmp(&right.id))
    });
    out.truncate(limit);
    Ok(out)
}

pub(in crate::store::redb::graph_store) fn list_unresolved_from<D: ReadableDatabase>(
    db: &D,
    limit: usize,
) -> Result<Vec<UnresolvedNode>, GraphStoreError> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let txn = db.begin_read()?;
    let t = txn.open_table(UNRESOLVED)?;
    let mut out = Vec::new();
    for entry in t.iter()? {
        let (_, value) = entry?;
        out.push(bincode::deserialize::<UnresolvedNode>(value.value())?);
    }
    out.sort_by(|left, right| {
        left.file_path
            .cmp(&right.file_path)
            .then_with(|| left.name.cmp(&right.name))
            .then_with(|| left.id.cmp(&right.id))
    });
    out.truncate(limit);
    Ok(out)
}
