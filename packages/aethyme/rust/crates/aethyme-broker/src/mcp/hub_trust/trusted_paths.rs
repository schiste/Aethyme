use super::*;

#[derive(Clone, Copy)]
pub(super) enum Kind {
    Directory,
    File,
}

/// `Ok` when `path` is absent, or is a real file or directory of `uid` that
/// no other user can write.
pub(super) fn private_to_owner(path: &Path, kind: Kind, uid: u32) -> Result<(), String> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(format!("{}: {error}", path.display())),
    };
    let right_kind = match kind {
        Kind::Directory => metadata.is_dir(),
        Kind::File => metadata.is_file(),
    };
    if !right_kind {
        return Err(format!(
            "{} is not a plain {}",
            path.display(),
            match kind {
                Kind::Directory => "directory",
                Kind::File => "file",
            }
        ));
    }
    if metadata.uid() != uid {
        return Err(format!("{} belongs to another user", path.display()));
    }
    if metadata.mode() & 0o022 != 0 {
        return Err(format!("{} is writable by group or others", path.display()));
    }
    Ok(())
}

/// The session worktree roots of the repository whose main checkout is
/// `main_root`, and the directory that holds every repository's roots.
pub(super) fn session_roots(main_root: &Path) -> Vec<PathBuf> {
    let plan = crate::verification::default_worktree_root_plan(main_root);
    let mut roots = Vec::new();
    for (root, source) in crate::broker::lifecycle::worktree_root_candidates_for(&plan) {
        let root = root.canonicalize().unwrap_or(root);
        // A host-wide worktree volume holds every repository's roots: all of
        // it is session-writable. A repository-local fallback does not.
        if !matches!(source, crate::WorktreeRootSource::RepositoryFallback)
            && let Some(parent) = root.parent()
        {
            roots.push(parent.to_path_buf());
        }
        roots.push(root);
    }
    roots
}

pub(super) fn inside_any(path: &Path, roots: &[PathBuf]) -> bool {
    roots.iter().any(|root| path.starts_with(root))
}

impl HostResolver {
    /// Every directory a session on this host is known to write, whatever
    /// repository a request names: the `worktrees` directory of each host
    /// state directory this host could use (the hub's own, the environment's
    /// and the platform defaults), and the session roots of every repository
    /// the owner has trusted (their trust records name the files).
    pub(crate) fn host_session_roots(&self, mcp_dir: &Path) -> Vec<PathBuf> {
        let _span = crate::phase_telemetry::span("mcp_hub_host_session_roots");
        let (mut states, _) = crate::host_state::host_directory_candidates();
        states.extend(self.state_dir.clone());
        let mut roots: Vec<PathBuf> = states
            .into_iter()
            .map(|state| super::super::checkouts::canonical_or_lexical(&state.join("worktrees")))
            .collect();
        for file in trust::recorded_paths(mcp_dir) {
            // `<repository>/.aethyme/mcp.toml`, and only a main checkout: a
            // `.git` file would name a worktree the client could control.
            let Some(root) = file.parent().and_then(Path::parent) else {
                continue;
            };
            let is_main_checkout = std::fs::symlink_metadata(root.join(".git"))
                .is_ok_and(|metadata| metadata.is_dir());
            if !is_main_checkout {
                continue;
            }
            let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
            if !inside_any(&root, &roots) {
                roots.extend(session_roots(&root));
            }
        }
        roots.sort();
        roots.dedup();
        roots
    }
}
