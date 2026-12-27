//! Reading HEAD and the index of a checkout from its files.

use super::*;

fn object_id(text: &str) -> Result<String, ()> {
    let id = text.trim();
    if matches!(id.len(), 40 | 64) && id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        Ok(id.to_ascii_lowercase())
    } else {
        Err(())
    }
}

/// The commit HEAD names: detached, or through the branch it points at.
pub(super) fn read_head_commit(
    git_dir: &std::path::Path,
    common_dir: &std::path::Path,
) -> Result<Option<String>, ()> {
    let Some(text) = read_optional(&git_dir.join("HEAD"))? else {
        return Ok(None);
    };
    match text.trim().strip_prefix("ref:") {
        Some(target) => read_ref_commit(common_dir, target.trim()),
        None => object_id(&text).map(Some),
    }
}

/// A branch or other ref under the common directory: its loose file, else
/// its line in `packed-refs`. `Ok(None)` when neither names it.
pub(super) fn read_ref_commit(
    common_dir: &std::path::Path,
    name: &str,
) -> Result<Option<String>, ()> {
    if !name.starts_with("refs/")
        || name
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return Err(());
    }
    if let Some(text) = read_optional(&common_dir.join(name))? {
        return object_id(&text).map(Some);
    }
    let Some(packed) = read_optional(&common_dir.join("packed-refs"))? else {
        return Ok(None);
    };
    for line in packed.lines() {
        if line.starts_with('#') || line.starts_with('^') {
            continue;
        }
        if let Some((id, reference)) = line.split_once(' ')
            && reference.trim() == name
        {
            return object_id(id).map(Some);
        }
    }
    Ok(None)
}

/// The identity of a checkout's index file; `Ok(None)` when it has none.
pub(super) fn index_identity(git_dir: &std::path::Path) -> Result<Option<IndexIdentity>, ()> {
    use std::os::unix::fs::MetadataExt as _;
    match std::fs::symlink_metadata(git_dir.join("index")) {
        Ok(index) => Ok(Some((
            index.dev(),
            index.ino(),
            index.mtime(),
            index.mtime_nsec(),
            index.len(),
        ))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(()),
    }
}
