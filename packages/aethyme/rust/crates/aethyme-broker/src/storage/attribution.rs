//! Attributing unmarked roots to this repository.

use super::*;

/// Prove ownership from Git, never from a guess. A root belongs to this
/// repository when every Git worktree directly under it is one this
/// repository registered, and there is at least one, or when its name is
/// exactly the key this repository's broker would create it under. A single
/// worktree registered elsewhere, or none at all under a foreign name, leaves
/// it unattributable: a marker is what later lets cleanup remove strays, so
/// writing one on weaker evidence would authorize removing someone else's
/// directories.
pub(super) fn attribute_root(root: &Path, this: &ThisRepository) -> Attribution {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Attribution::Unattributable("its entries cannot be listed".into());
    };
    let mut worktrees = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if is_real_directory(&path)
            && !is_infrastructure(&entry.file_name())
            && has_git_marker(&path)
        {
            worktrees.push(normalise(&path));
        }
    }
    worktrees.sort();
    let foreign: Vec<&PathBuf> = worktrees
        .iter()
        .filter(|path| !this.registered.contains(*path))
        .collect();
    if let Some(first) = foreign.first() {
        return Attribution::Unattributable(format!(
            "{} of its {} Git worktrees {} not registered in this repository (first: {})",
            foreign.len(),
            worktrees.len(),
            if foreign.len() == 1 { "is" } else { "are" },
            first.display()
        ));
    }
    let named_for_this = root
        .file_name()
        .is_some_and(|name| name.to_string_lossy() == this.key);
    if worktrees.is_empty() && !named_for_this {
        return Attribution::Unattributable(
            "it holds no Git worktree and its name is not this repository's key, so nothing ties it to a repository".into(),
        );
    }
    Attribution::ThisRepository {
        registered: worktrees.len(),
    }
}

/// Report, and with `apply` record, which unmarked host worktree roots belong
/// to the repository containing `path_inside_repo`.
///
/// Writing a marker removes nothing. It lets the reviewed, digest-confirmed
/// `gc storage` plan reconcile the root against this repository's Git
/// registrations and session ledger, as it does every root the broker created
/// since markers existed. The proof is re-taken immediately before each
/// write, and an existing marker is never replaced.
pub fn storage_attribute(
    path_inside_repo: &Path,
    apply: bool,
) -> Result<StorageAttributionReport, StorageError> {
    let context = capture_storage_context_for_path(path_inside_repo)?;
    storage_attribute_with_context(path_inside_repo, apply, &context)
}

pub(crate) fn storage_attribute_with_context(
    path_inside_repo: &Path,
    apply: bool,
    context: &crate::broker::BrokerStorageContext,
) -> Result<StorageAttributionReport, StorageError> {
    let checkout = GitRepo::discover(path_inside_repo)?;
    let main_root = checkout.main_root()?;
    validate_storage_context(&main_root, context)?;
    let storage_layout = storage_layout_with_context(&main_root, context)?;
    let storage_root = normalise(&absolute_path(&main_root, storage_layout.path()));
    let this = ThisRepository::observe(&main_root)?;
    let paths = storage_root_entries(&storage_root, &storage_layout)?;
    let mut roots = Vec::new();
    for path in paths {
        // Only an unmarked root is in question. A checkout sitting where a
        // root belongs is reported by the storage plan, not attributed.
        if !is_real_directory(&path)
            || is_infrastructure(path.file_name().unwrap_or_default())
            || has_git_marker(&path)
        {
            continue;
        }
        let path = normalise(&path);
        let observation = read_marker(&path);
        if observation.status == StorageMarkerStatus::Valid {
            continue;
        }
        if observation.status == StorageMarkerStatus::Invalid {
            roots.push(StorageAttribution {
                root: path,
                attributable: false,
                marked: false,
                registered_worktree_count: 0,
                reason: format!(
                    "{}; an existing marker is never replaced, so repair or remove it by hand",
                    observation
                        .error
                        .unwrap_or_else(|| "its ownership marker is invalid".into())
                ),
            });
            continue;
        }
        let attribution = match attribute_root(&path, &this) {
            Attribution::ThisRepository { registered } => {
                let reason = if registered == 0 {
                    "its name is this repository's worktree-root key".to_string()
                } else {
                    format!(
                        "all {registered} of its Git {} registered in this repository",
                        if registered == 1 {
                            "worktree is"
                        } else {
                            "worktrees are"
                        }
                    )
                };
                let marked = if apply {
                    write_attributed_marker(&path, &this).map_err(|source| StorageError::Io {
                        path: path.join(WORKTREE_ROOT_MARKER),
                        source,
                    })?
                } else {
                    false
                };
                StorageAttribution {
                    root: path,
                    attributable: true,
                    marked,
                    registered_worktree_count: registered,
                    reason,
                }
            }
            Attribution::Unattributable(reason) => StorageAttribution {
                root: path,
                attributable: false,
                marked: false,
                registered_worktree_count: 0,
                reason,
            },
        };
        roots.push(attribution);
    }
    Ok(StorageAttributionReport {
        schema_version: STORAGE_ATTRIBUTION_SCHEMA_VERSION,
        storage_root,
        repository_root: this.main_root.clone(),
        repository_key: this.key.clone(),
        applied: apply,
        roots,
    })
}

/// Write the marker the broker would have written when it created `root`.
/// `Ok(false)` when a marker appeared in the meantime: it is left untouched,
/// because the hard link that publishes the new one never replaces a file.
pub(super) fn write_attributed_marker(root: &Path, this: &ThisRepository) -> std::io::Result<bool> {
    // Re-take the proof at the moment of writing: a worktree registered
    // elsewhere may have been added since the report was read.
    if !matches!(
        attribute_root(root, this),
        Attribution::ThisRepository { .. }
    ) {
        return Ok(false);
    }
    let marker = WorktreeRootMarker {
        schema_version: WORKTREE_ROOT_SCHEMA_VERSION,
        repository_key: this.key.clone(),
        repository_root: this.main_root.clone(),
    };
    let mut bytes = serde_json::to_vec_pretty(&marker).map_err(std::io::Error::other)?;
    bytes.push(b'\n');
    let temporary = root.join(format!(
        ".aethyme-worktree-root.{}.{}.tmp",
        std::process::id(),
        now_ms()
    ));
    {
        use std::io::Write as _;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
    }
    let published = crate::host_state::protect_host_state_path(&temporary, false)
        .and_then(|()| std::fs::hard_link(&temporary, root.join(WORKTREE_ROOT_MARKER)));
    let _ = std::fs::remove_file(&temporary);
    match published {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(error) => Err(error),
    }
}
