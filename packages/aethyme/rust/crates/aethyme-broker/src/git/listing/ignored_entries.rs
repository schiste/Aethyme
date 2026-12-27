//! Reading the ignored paths of that listing.

use super::*;

pub(in super::super) fn parse_ignored_paths_with_cap(
    output: &[u8],
    args: &[&str],
    max_entries: usize,
) -> Result<Vec<String>, GitError> {
    let terminators = output
        .iter()
        .filter(|byte| **byte == 0)
        .take(max_entries.saturating_add(1))
        .count();
    if terminators > max_entries {
        return Err(GitError::UntrustedOutput {
            detail: format!(
                "git {} returned more than {max_entries} ignored paths",
                args.join(" ")
            ),
        });
    }
    parse_nul_paths_strict(output, args)
}

pub(in super::super) fn validate_relative_git_path(
    path: &str,
    args: &[&str],
) -> Result<(), GitError> {
    let invalid = || GitError::UntrustedOutput {
        detail: format!(
            "git {} returned an invalid relative ignored path",
            args.join(" ")
        ),
    };
    if path.is_empty()
        || path.starts_with('/')
        || path
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
        || Path::new(path)
            .components()
            .any(|component| !matches!(component, std::path::Component::Normal(_)))
    {
        return Err(invalid());
    }
    Ok(())
}

pub(in super::super) fn is_broker_protected_ignored_path(relative: &str) -> bool {
    if relative
        .split('/')
        .any(|component| matches!(component, ".git" | ".jj" | ".aethyme"))
    {
        return true;
    }

    crate::runtime_paths::broker_runtime_ignore_patterns().any(|pattern| {
        let pattern = pattern.trim_end_matches('*').trim_end_matches('/');
        relative == pattern
            || relative
                .strip_prefix(pattern)
                .is_some_and(|suffix| suffix.starts_with('/'))
            || pattern
                .strip_prefix(relative)
                .is_some_and(|suffix| suffix.starts_with('/'))
    })
}

/// Check only a Git-collapsed directory root. `symlink_metadata` is used for
/// every component so an ignored symlink or a symlinked parent is never
/// promoted to a directory candidate.
pub(super) fn ignored_directory_is_real(
    root: &Path,
    relative: &str,
    args: &[&str],
    deadline: Instant,
) -> Result<bool, GitError> {
    let components = relative.split('/').collect::<Vec<_>>();
    let mut path = root.to_path_buf();
    for (index, component) in components.iter().enumerate() {
        ensure_bounded_git_listing_before(deadline, args)?;
        path.push(component);
        let metadata = fs::symlink_metadata(&path).map_err(|source| GitError::UntrustedOutput {
            detail: format!(
                "could not verify an ignored directory from git {}: {source}",
                args.join(" ")
            ),
        })?;
        let file_type = metadata.file_type();
        if file_type.is_symlink() {
            return Ok(false);
        }
        if index + 1 < components.len() && !file_type.is_dir() {
            return Err(GitError::UntrustedOutput {
                detail: format!("ignored directory changed during git {}", args.join(" ")),
            });
        }
        if index + 1 == components.len() {
            return Ok(file_type.is_dir());
        }
    }
    Ok(false)
}
