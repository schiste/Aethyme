//! Only a host-bound, read-only snapshot may serve an otherwise empty root.
use std::path::{Path, PathBuf};
pub(super) fn select(root: &Path) -> Option<PathBuf> {
    let dest = PathBuf::from(std::env::var_os("AETHYME_KNOWLEDGE_READ_SNAPSHOT")?);
    let scope = PathBuf::from(std::env::var_os("AETHYME_KNOWLEDGE_READ_SCOPE")?);
    if !dest.is_absolute()
        || !scope.is_absolute()
        || scope != root
        || std::fs::symlink_metadata(root.join(".aethyme/knowledge"))
            .err()?
            .kind()
            != std::io::ErrorKind::NotFound
        || dest.canonicalize().ok()? != dest
    {
        return None;
    }
    Some(dest)
}

/// Where the source files are. A companion snapshot holds only the catalogue.
pub(crate) fn checkout(root: &Path) -> PathBuf {
    let bound = |name| std::env::var_os(name).map(PathBuf::from);
    match (
        bound("AETHYME_KNOWLEDGE_READ_SNAPSHOT"),
        bound("AETHYME_KNOWLEDGE_READ_SCOPE"),
    ) {
        (Some(snapshot), Some(scope)) if snapshot == root && scope.is_absolute() => scope,
        _ => root.to_path_buf(),
    }
}
