use super::*;

/// `path` itself when it is a directory, else its nearest existing ancestor.
pub(crate) fn existing_directory(path: &Path) -> Option<PathBuf> {
    path.ancestors()
        .find(|candidate| candidate.is_dir())
        .and_then(|dir| dir.canonicalize().ok())
}

/// `path` canonicalized when it exists, else its nearest existing ancestor
/// canonicalized with the rest appended, so comparisons survive symlinked
/// prefixes such as macOS `/var` -> `/private/var`.
pub(crate) fn canonical_or_lexical(path: &Path) -> PathBuf {
    if let Ok(canonical) = path.canonicalize() {
        return canonical;
    }
    let mut suffix = Vec::new();
    let mut current = path;
    while let Some(parent) = current.parent() {
        if let Some(name) = current.file_name() {
            suffix.push(name.to_os_string());
        }
        if let Ok(canonical) = parent.canonicalize() {
            let mut result = canonical;
            for name in suffix.iter().rev() {
                result.push(name);
            }
            return result;
        }
        current = parent;
    }
    path.to_path_buf()
}
