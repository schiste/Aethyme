//! Places a collaboration root must not be.

use super::*;

impl CollaborationRoot {
    /// An exact collaboration-state root selected by an embedding broker.
    pub(crate) fn at_path(path: &Path) -> Self {
        Self {
            path: path.to_path_buf(),
            source: RootSource::Explicit,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn source(&self) -> RootSource {
        self.source
    }
}

/// Every directory the collaboration root of `main_root` must avoid: each
/// worktree container and host cache any process on this host could resolve
/// for this repository, and the checkout itself.
///
/// A container is listed for every host state directory a process could
/// resolve, not only this one, because a shell with different settings
/// sweeps its own (L0 slice C §4.1): a state directory named inside the
/// platform default's `worktrees/` would otherwise pass here and be
/// enumerated there.
pub fn forbidden_roots(main_root: &Path) -> Vec<ForbiddenRoot> {
    let absolute = |path: PathBuf| {
        if path.is_absolute() {
            path
        } else {
            main_root.join(path)
        }
    };
    let entry = |path: PathBuf, kind| ForbiddenRoot {
        path: absolute(path),
        kind,
    };
    let mut roots = vec![entry(
        main_root.to_path_buf(),
        ForbiddenKind::RepositoryCheckout,
    )];
    if let Some(container) =
        std::env::var_os("AETHYME_WORKTREE_ROOT").filter(|value| !value.is_empty())
    {
        roots.push(entry(container.into(), ForbiddenKind::WorktreeContainer));
    }
    if let Ok(Some(config)) = crate::worktree_location::WorktreeLocationConfig::load(main_root)
        && let Some(container) = config.root
    {
        roots.push(entry(container, ForbiddenKind::WorktreeContainer));
    }
    let (states, caches) = crate::host_state::host_directory_candidates();
    for state in states {
        roots.push(entry(
            state.join("worktrees"),
            ForbiddenKind::WorktreeContainer,
        ));
    }
    for cache in caches {
        roots.push(entry(cache, ForbiddenKind::HostCache));
    }
    roots
}
