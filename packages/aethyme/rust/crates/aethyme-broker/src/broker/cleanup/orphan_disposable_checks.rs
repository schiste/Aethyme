//! Which ignored paths count as disposable.

use super::*;

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn path_is_under_disposable_prefix(path: &str, prefixes: &[String]) -> bool {
    prefixes.iter().any(|prefix| {
        prefix
            .strip_suffix('/')
            .is_some_and(|root| path == root || path.starts_with(prefix))
    })
}

fn valid_disposable_ignored_prefix(prefix: &str) -> bool {
    let Some(path) = prefix.strip_suffix('/') else {
        return false;
    };
    !path.is_empty()
        && !path.starts_with('/')
        && path
            .split('/')
            .all(|component| !component.is_empty() && component != "." && component != "..")
}

pub(super) fn validate_disposable_prefixes(prefixes: &[String]) -> Result<(), String> {
    let prefix_bytes = prefixes
        .iter()
        .try_fold(0_usize, |total, prefix| total.checked_add(prefix.len()));
    if prefixes.len() > MAX_ORPHAN_DISPOSABLE_PREFIXES
        || prefixes.iter().any(|prefix| {
            prefix.len() > MAX_ORPHAN_DISPOSABLE_PREFIX_BYTES
                || !valid_disposable_ignored_prefix(prefix)
        })
        || prefix_bytes.is_none_or(|bytes| bytes > MAX_ORPHAN_DISPOSABLE_PREFIX_TOTAL_BYTES)
        || prefixes.windows(2).any(|pair| pair[0] >= pair[1])
    {
        return Err("the durable cleanup proof has invalid ignored directory prefixes".into());
    }
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn tracked_tree_contains_directory(
    files: &std::collections::BTreeMap<String, crate::git::GitTreeFile>,
    directory: &str,
    deadline: std::time::Instant,
) -> Result<bool, String> {
    if std::time::Instant::now() >= deadline {
        return Err("tracked tree directory lookup exceeded its time budget".into());
    }
    let mut prefix = String::with_capacity(directory.len().saturating_add(1));
    prefix.push_str(directory);
    prefix.push('/');
    Ok(files
        .range::<str, _>((
            std::ops::Bound::Included(prefix.as_str()),
            std::ops::Bound::Unbounded,
        ))
        .next()
        .is_some_and(|(path, _)| path.starts_with(&prefix)))
}
