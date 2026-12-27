//! The storage roots of a context and their entries.

use super::*;

pub(super) fn storage_layout_with_context(
    main_root: &Path,
    context: &crate::broker::BrokerStorageContext,
) -> Result<StorageRootLayout, StorageError> {
    let repository = GitRepo::discover(main_root)?;
    let git_common_dir = repository.git_common_dir()?;
    let plan = crate::broker::lifecycle::plan_worktree_root_with_context(
        main_root,
        Some(&git_common_dir),
        context,
    );
    storage_layout_from_worktree_root_plan(&plan)
}

fn storage_layout_from_worktree_root_plan(
    plan: &crate::broker::WorktreeRootPlan,
) -> Result<StorageRootLayout, StorageError> {
    if let Some(reason) = &plan.storage_context_refusal {
        return Err(StorageError::Unavailable {
            reason: reason.clone(),
        });
    }

    let layout = match plan.preferred_source {
        Some(crate::broker::WorktreeRootSource::LibraryOverride) => plan
            .preferred_root
            .as_ref()
            .map(|root| StorageRootLayout::DirectRoot(root.clone())),
        Some(crate::broker::WorktreeRootSource::RepositoryConfig)
            if plan.preferred_unavailable_reason.is_some() =>
        {
            plan.host_state_fallback_root
                .as_deref()
                .and_then(Path::parent)
                .map(|root| StorageRootLayout::KeyedContainer(root.to_path_buf()))
        }
        Some(
            crate::broker::WorktreeRootSource::RepositoryConfig
            | crate::broker::WorktreeRootSource::EnvironmentOverride
            | crate::broker::WorktreeRootSource::HostState,
        ) => plan
            .root_container
            .as_ref()
            .map(|root| StorageRootLayout::KeyedContainer(root.clone())),
        Some(crate::broker::WorktreeRootSource::RepositoryFallback) => plan
            .preferred_root
            .as_ref()
            .map(|root| StorageRootLayout::KeyedContainer(root.clone())),
        None => None,
    };
    let Some(layout) = layout else {
        let reason = if let Some(unavailable) = &plan.preferred_unavailable_reason {
            format!(
                "the configured worktree root is unavailable and no captured host-state fallback is available: {unavailable}; set AETHYME_WORKTREE_ROOT or AETHYME_HOST_STATE_DIR explicitly"
            )
        } else {
            "no eligible captured host-state directory is available; set AETHYME_WORKTREE_ROOT or AETHYME_HOST_STATE_DIR explicitly".to_string()
        };
        return Err(StorageError::Unavailable { reason });
    };

    if path_is_inside(&plan.repository_root, layout.path()) {
        return Err(StorageError::Unavailable {
            reason: format!(
                "{} resolves inside repository {}; choose an external host storage root",
                layout.path().display(),
                plan.repository_root.display()
            ),
        });
    }
    Ok(layout)
}

/// Return the roots represented by a selected storage layout. Keyed
/// containers enumerate their repository children; a direct root is itself
/// the one repository root and its children are sessions beneath that root.
pub(super) fn storage_root_entries(
    storage_root: &Path,
    layout: &StorageRootLayout,
) -> Result<Vec<PathBuf>, StorageError> {
    storage_root_entries_with_limit(storage_root, layout, STORAGE_ROOT_MAX_ENTRIES)
}

pub(super) fn storage_root_entries_with_limit(
    storage_root: &Path,
    layout: &StorageRootLayout,
    max_entries: usize,
) -> Result<Vec<PathBuf>, StorageError> {
    match std::fs::symlink_metadata(storage_root) {
        Ok(metadata) if metadata.is_dir() => {
            if layout.is_direct() {
                return Ok(vec![storage_root.to_path_buf()]);
            }
            let entries = std::fs::read_dir(storage_root).map_err(|source| StorageError::Io {
                path: storage_root.to_path_buf(),
                source,
            })?;
            let mut paths = Vec::new();
            for entry in entries {
                let entry = entry.map_err(|source| StorageError::Io {
                    path: storage_root.to_path_buf(),
                    source,
                })?;
                if paths.len() >= max_entries {
                    return Err(StorageError::Unavailable {
                        reason: "storage-root inventory exceeded its entry bound".into(),
                    });
                }
                paths.push(entry.path());
            }
            paths.sort_by(|left, right| left.to_string_lossy().cmp(&right.to_string_lossy()));
            Ok(paths)
        }
        Ok(_) => Err(StorageError::Unavailable {
            reason: format!("{} is not a directory", storage_root.display()),
        }),
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(source) => Err(StorageError::Io {
            path: storage_root.to_path_buf(),
            source,
        }),
    }
}
