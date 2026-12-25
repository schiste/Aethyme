//! Reading operations and heads from the store.

use super::*;

pub(super) fn store(repo: &Path) -> PathBuf {
    repo.join("op_store")
}

pub(super) fn read_operation(repo: &Path, id: &str) -> Option<Operation> {
    decode_operation(&read_bounded(&store(repo).join("operations").join(id))?)
}

pub(super) fn read_heads(repo: &Path) -> Result<BTreeSet<String>, WalkError> {
    let entries = std::fs::read_dir(repo.join("op_heads").join("heads"))
        .map_err(|_| WalkError::HeadsUnreadable)?;
    let mut heads = BTreeSet::new();
    for entry in entries {
        let name = entry.map_err(|_| WalkError::HeadsUnreadable)?.file_name();
        if let Some(name) = name.to_str().filter(|name| is_id(name)) {
            heads.insert(name.to_string());
        }
    }
    if heads.is_empty() {
        return Err(WalkError::NoHeads);
    }
    Ok(heads)
}
