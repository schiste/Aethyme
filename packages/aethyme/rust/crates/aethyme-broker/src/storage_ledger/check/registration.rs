//! Registering roots, adoption and gate budgets.

use super::*;

/// Remember an exact root, and for a worktree root the repository whose
/// root it is (a no-op when already known).
pub fn register_root(host_state: &Path, path: &Path, kind: RootKind, repository: Option<&Path>) {
    let file = host_state.join(ROOTS_FILE);
    let mut known = registered(host_state);
    if path == host_state {
        return;
    }
    match known.iter_mut().find(|entry| entry.path == path) {
        Some(entry) => match repository {
            Some(repository) if !entry.repositories.iter().any(|known| known == repository) => {
                entry.repositories.push(repository.to_path_buf());
            }
            _ => return,
        },
        None => known.push(Registered {
            path: path.to_path_buf(),
            kind,
            repositories: repository.map(Path::to_path_buf).into_iter().collect(),
        }),
    }
    crate::warn_unrecorded(
        "register a storage root",
        serde_json::to_vec(&known)
            .map_err(io::Error::other)
            .and_then(|bytes| write_atomically(&file, &bytes)),
    );
}

/// Adopt a directory as a storage root: write the marker and register it.
/// Refused for a repository's `.aethyme/`, a repository checkout, or a
/// path inside one.
pub fn adopt(host_state: &Path, path: &Path) -> Result<PathBuf, String> {
    let path = fs::canonicalize(path).map_err(|error| format!("{}: {error}", path.display()))?;
    if !path.is_dir() {
        return Err(format!("{} is not a directory", path.display()));
    }
    if path.ancestors().any(|ancestor| {
        ancestor.file_name().is_some_and(|name| name == ".aethyme")
            || ancestor.join(".git").exists()
    }) {
        return Err(format!(
            "{} is a repository or inside one; a repository's `.aethyme/` is never a storage root",
            path.display()
        ));
    }
    fs::write(
        path.join(STORAGE_ROOT_MARKER),
        "This directory is an Aethyme storage root (`aethyme storage adopt`).\n",
    )
    .map_err(|error| error.to_string())?;
    register_root(host_state, &path, RootKind::Storage, None);
    Ok(path)
}

/// Remember a repository's configured gate cache budget (a no-op when
/// unchanged).
pub fn register_gate_budget(host_state: &Path, repository: &str, bytes: u64) {
    let file = host_state.join(GATE_BUDGETS_FILE);
    let mut known: BTreeMap<String, u64> = fs::read(&file)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    if known.get(repository) == Some(&bytes) {
        return;
    }
    known.insert(repository.to_string(), bytes);
    crate::warn_unrecorded(
        "register a gate cache budget",
        serde_json::to_vec(&known)
            .map_err(io::Error::other)
            .and_then(|serialized| write_atomically(&file, &serialized)),
    );
}
