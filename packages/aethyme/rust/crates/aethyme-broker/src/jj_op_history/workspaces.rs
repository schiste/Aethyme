//! Reading what one workspace has checked out.

use super::*;

impl Workspace {
    pub(super) fn working_copy(root: &Path) -> PathBuf {
        root.join(".jj").join("working_copy")
    }

    pub(super) fn checkout(&self) -> PathBuf {
        Self::working_copy(&self.root).join("checkout")
    }
}

/// `workspace_store/index`: repeated field 1 of {1: name, 2: path relative
/// to `repo`}. A missing index is empty (JJ creates an empty one for older
/// repositories).
pub(super) fn workspace_index(repo: &Path) -> Result<Vec<(String, PathBuf)>, WalkError> {
    let path = repo.join("workspace_store").join("index");
    if std::fs::symlink_metadata(&path).is_err() {
        return Ok(Vec::new());
    }
    let bytes = read_bounded(&path).ok_or(WalkError::WorkspacesUnreadable)?;
    let mut indexed = Vec::new();
    for (field, range) in length_delimited(&bytes).ok_or(WalkError::WorkspacesUnreadable)? {
        if field != 1 {
            continue;
        }
        let entry = &bytes[range];
        let (mut name, mut relative) = (None, None);
        for (field, range) in length_delimited(entry).ok_or(WalkError::WorkspacesUnreadable)? {
            let text = std::str::from_utf8(&entry[range])
                .map_err(|_| WalkError::WorkspacesUnreadable)?
                .to_string();
            match field {
                1 => name = Some(text),
                2 => relative = Some(text),
                _ => {}
            }
        }
        let (Some(name), Some(relative)) = (name, relative) else {
            return Err(WalkError::WorkspacesUnreadable);
        };
        indexed.push((name, repo.join(relative)));
    }
    Ok(indexed)
}

/// A workspace's recorded operation, refusing any link on the way.
pub(super) fn read_workspace(name: &str, root: &Path) -> Result<Workspace, WalkError> {
    let working_copy = Workspace::working_copy(root);
    if !real_directory(&root.join(".jj")) || !real_directory(&working_copy) {
        return Err(WalkError::WorkspaceMissing);
    }
    let operation = read_bounded(&working_copy.join("checkout"))
        .as_deref()
        .and_then(checkout_operation)
        .map(|(id, _)| id)
        .ok_or(WalkError::CheckoutUnreadable)?;
    Ok(Workspace {
        name: name.to_string(),
        root: root.to_path_buf(),
        operation,
    })
}
