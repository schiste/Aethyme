//! Listing the repository, directories and unresolved symbols.

use super::*;

pub(in crate::store::redb::graph_store) fn list_files_from<D: ReadableDatabase>(
    db: &D,
    limit: usize,
) -> Result<Vec<FileNode>, GraphStoreError> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let txn = db.begin_read()?;
    let t = txn.open_table(FILES)?;
    let mut out = Vec::new();
    for entry in t.iter()? {
        let (_, value) = entry?;
        out.push(bincode::deserialize::<FileNode>(value.value())?);
    }
    out.sort_by(|left, right| {
        left.path
            .cmp(&right.path)
            .then_with(|| left.id.cmp(&right.id))
    });
    out.truncate(limit);
    Ok(out)
}

pub(in crate::store::redb::graph_store) fn list_functions_from<D: ReadableDatabase>(
    db: &D,
    limit: usize,
) -> Result<Vec<FunctionNode>, GraphStoreError> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let txn = db.begin_read()?;
    let t = txn.open_table(FUNCTIONS)?;
    let mut out = Vec::new();
    for entry in t.iter()? {
        let (_, value) = entry?;
        out.push(bincode::deserialize::<FunctionNode>(value.value())?);
    }
    out.sort_by(|left, right| {
        left.file_path
            .cmp(&right.file_path)
            .then_with(|| left.line.cmp(&right.line))
            .then_with(|| left.name.cmp(&right.name))
            .then_with(|| left.id.cmp(&right.id))
    });
    out.truncate(limit);
    Ok(out)
}

pub(in crate::store::redb::graph_store) fn list_classes_from<D: ReadableDatabase>(
    db: &D,
    limit: usize,
) -> Result<Vec<ClassNode>, GraphStoreError> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let txn = db.begin_read()?;
    let t = txn.open_table(CLASSES)?;
    let mut out = Vec::new();
    for entry in t.iter()? {
        let (_, value) = entry?;
        out.push(bincode::deserialize::<ClassNode>(value.value())?);
    }
    out.sort_by(|left, right| {
        left.file_path
            .cmp(&right.file_path)
            .then_with(|| left.line.cmp(&right.line))
            .then_with(|| left.name.cmp(&right.name))
            .then_with(|| left.id.cmp(&right.id))
    });
    out.truncate(limit);
    Ok(out)
}
