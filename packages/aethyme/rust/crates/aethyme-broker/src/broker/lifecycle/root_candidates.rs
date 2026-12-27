//! The candidate worktree roots, in fallback order.

use super::*;

/// Read-only root order used by both session preparation and exact-tree
/// verification. Configured roots may fall back through host state to the
/// repository; host state may fall back to the repository. Explicit roots are
/// strict: an unavailable environment or library override is an error, not a
/// reason to put work on a different volume.
pub(crate) fn worktree_root_candidates_for(
    plan: &WorktreeRootPlan,
) -> Vec<(PathBuf, WorktreeRootSource)> {
    if plan.storage_context_refusal.is_some() {
        return Vec::new();
    }
    let mut candidates = Vec::new();
    match plan.preferred_source {
        Some(WorktreeRootSource::RepositoryConfig) => {
            if plan.preferred_unavailable_reason.is_none()
                && let Some(root) = &plan.preferred_root
            {
                candidates.push((root.clone(), WorktreeRootSource::RepositoryConfig));
            }
            if let Some(root) = &plan.host_state_fallback_root {
                candidates.push((root.clone(), WorktreeRootSource::HostState));
            }
            candidates.push((
                plan.legacy_fallback_root.clone(),
                WorktreeRootSource::RepositoryFallback,
            ));
        }
        Some(WorktreeRootSource::HostState) => {
            if let Some(root) = &plan.preferred_root {
                candidates.push((root.clone(), WorktreeRootSource::HostState));
            }
            candidates.push((
                plan.legacy_fallback_root.clone(),
                WorktreeRootSource::RepositoryFallback,
            ));
        }
        Some(
            source
            @ (WorktreeRootSource::EnvironmentOverride | WorktreeRootSource::LibraryOverride),
        ) => {
            if let Some(root) = &plan.preferred_root {
                candidates.push((root.clone(), source));
            }
        }
        Some(WorktreeRootSource::RepositoryFallback) | None => {
            candidates.push((
                plan.legacy_fallback_root.clone(),
                WorktreeRootSource::RepositoryFallback,
            ));
        }
    }
    candidates
}

pub(super) fn configured_root_unavailable_for(
    main_root: &Path,
    base: &Path,
    min_free_bytes: u64,
) -> Option<String> {
    if let Some(reason) = crate::worktree_location::base_unavailable_reason(base) {
        return Some(reason);
    }
    match root_path_is_inside_repository(main_root, base) {
        Ok(true) => {
            return Some(format!(
                "{} resolves inside repository {}",
                base.display(),
                main_root.display()
            ));
        }
        Ok(false) => {}
        Err(reason) => return Some(reason),
    }
    match crate::disk_headroom::available_bytes_for(main_root, base) {
        Some(free) if free < min_free_bytes => Some(format!(
            "{} has {} free, below the {} required (worktrees.min_free_bytes)",
            base.display(),
            crate::disk_headroom::format_gibibytes(free),
            crate::disk_headroom::format_gibibytes(min_free_bytes)
        )),
        _ => None,
    }
}

pub(super) fn root_path_is_inside_repository(
    main_root: &Path,
    path: &Path,
) -> Result<bool, String> {
    let repository = canonical_prefix(main_root)?;
    let candidate = canonical_prefix(path)?;
    Ok(candidate.starts_with(repository))
}

/// Resolve the nearest existing ancestor, then walk the missing suffix while
/// resolving every component that exists. A `..` after a missing component is
/// ambiguous: it can skip the directory `create_dir_all` would first create,
/// or re-enter an existing symlink. Refuse it before any root is created.
pub(crate) fn canonical_prefix(path: &Path) -> Result<PathBuf, String> {
    for ancestor in path.ancestors() {
        let Ok(mut resolved) = ancestor.canonicalize() else {
            continue;
        };
        let remainder = path.strip_prefix(ancestor).unwrap_or(Path::new(""));
        let mut unresolved_component = false;
        for component in remainder.components() {
            match component {
                std::path::Component::Prefix(prefix) => resolved.push(prefix.as_os_str()),
                std::path::Component::RootDir => {
                    resolved = PathBuf::from(std::path::MAIN_SEPARATOR.to_string());
                    unresolved_component = false;
                }
                std::path::Component::CurDir => {}
                std::path::Component::ParentDir => {
                    if unresolved_component {
                        return Err(format!(
                            "{} contains `..` after a missing path component; refusing ambiguous path resolution",
                            path.display()
                        ));
                    }
                    resolved.pop();
                }
                std::path::Component::Normal(name) => {
                    let candidate = resolved.join(name);
                    match candidate.canonicalize() {
                        Ok(canonical) => {
                            resolved = canonical;
                            unresolved_component = false;
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                            resolved = candidate;
                            unresolved_component = true;
                        }
                        Err(error) => {
                            return Err(format!(
                                "cannot resolve path component {}: {error}",
                                candidate.display()
                            ));
                        }
                    }
                }
            }
        }
        return Ok(resolved);
    }
    Err(format!(
        "no existing ancestor can be resolved for {}",
        path.display()
    ))
}
