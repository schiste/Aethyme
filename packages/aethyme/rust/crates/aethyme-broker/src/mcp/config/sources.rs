use super::*;

/// Whether `name` is inherited under [`EnvInherit::Default`].
pub fn inherited_by_default(name: &str) -> bool {
    DEFAULT_INHERITED.contains(&name) || name.starts_with("LC_") || name.starts_with("XDG_")
}

impl Sources {
    /// The real host and the checkout containing `caller_cwd`.
    pub fn discover(caller_cwd: &Path) -> Self {
        let host_file = crate::host_state::default_host_state_dir().map(|dir| dir.join(HOST_FILE));
        let repository = repository_anchor(caller_cwd);
        let trusted_digests = match (&repository, super::super::host_directory()) {
            (Some((_, anchor)), Some(directory)) => {
                super::super::trust::trusted_digests(&directory, &anchor.identity)
            }
            _ => Vec::new(),
        };
        Self {
            host_file,
            repository,
            trusted_digests,
        }
    }
}

/// The checkout containing `path` and its repository anchor.
pub fn repository_anchor(path: &Path) -> Option<(PathBuf, RepositoryAnchor)> {
    let repository = crate::GitRepo::discover(path).ok()?;
    let checkout = repository.root().to_path_buf();
    let common_dir = repository.git_common_dir().ok()?;
    let main_root = repository.main_root().ok()?;
    let identity = crate::host_state::repository_key(&main_root, Some(&common_dir));
    Some((
        checkout,
        RepositoryAnchor {
            main_root: canonical_or_lexical(&main_root),
            identity,
        },
    ))
}
