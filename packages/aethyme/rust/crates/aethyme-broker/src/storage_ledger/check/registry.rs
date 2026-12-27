//! Which repositories and storage roots are registered.

use super::*;

/// A registered root.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Registered {
    pub(super) path: PathBuf,
    pub(super) kind: RootKind,
    #[serde(default)]
    pub(super) repositories: Vec<PathBuf>,
}

pub(super) fn registered(host_state: &Path) -> Vec<Registered> {
    fs::read(host_state.join(ROOTS_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// The main checkouts recorded with every registered worktree root, whether
/// or not they still exist. Reads the registration file only: no root is
/// opened.
pub(crate) fn registered_repositories(host_state: &Path) -> Vec<PathBuf> {
    registered(host_state)
        .into_iter()
        .filter(|entry| entry.kind == RootKind::WorktreeRoot)
        .flat_map(|entry| entry.repositories)
        .collect()
}

/// Every storage root `aethyme storage adopt` registered, mounted or not, in
/// registration order (exact paths, never searched for).
pub fn adopted_storage_roots(host_state: &Path) -> Vec<PathBuf> {
    registered(host_state)
        .into_iter()
        .filter(|entry| entry.kind == RootKind::Storage)
        .map(|entry| entry.path)
        .collect()
}

/// The roots: host state and host cache (exact), registered worktree roots
/// (exact configured paths), and storage roots that carry the marker.
pub fn roots(host_state: &Path, host_cache: Option<&Path>) -> Vec<Root> {
    let mut roots = vec![Root::new(host_state, RootKind::HostState)];
    if let Some(cache) = host_cache.filter(|cache| cache.is_dir()) {
        roots.push(Root::new(cache, RootKind::HostCache));
    }
    for entry in registered(host_state) {
        let usable = entry.path.is_dir()
            && !roots.iter().any(|root| root.path == entry.path)
            && match entry.kind {
                RootKind::Storage => entry.path.join(STORAGE_ROOT_MARKER).is_file(),
                RootKind::WorktreeRoot => true,
                RootKind::HostState | RootKind::HostCache => false,
            };
        if usable {
            roots.push(Root {
                path: entry.path,
                kind: entry.kind,
                repositories: entry.repositories,
            });
        }
    }
    roots
}
