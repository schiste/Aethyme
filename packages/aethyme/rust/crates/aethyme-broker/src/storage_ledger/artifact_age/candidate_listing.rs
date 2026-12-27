//! Listing the directories the step considers.

use super::*;

fn is_staged_name(name: &str) -> bool {
    name.starts_with(super::super::check::STAGED_DELETION_PREFIX)
}

/// Cargo targets found, and staged leftovers of earlier removals beside
/// them.
#[derive(Debug, Default)]
pub(super) struct Found {
    pub(super) targets: Vec<PathBuf>,
    pub(super) staged: Vec<PathBuf>,
}

/// The Cargo targets of the main checkout `checkout`: directories named
/// `target` carrying the tag, at most [`MAIN_CHECKOUT_DEPTH`] levels down,
/// never inside a hidden directory, `node_modules` or a target.
pub(super) fn main_checkout_targets(checkout: &Path, found: &mut Found) {
    let mut pending = vec![(checkout.to_path_buf(), 0_usize)];
    let mut listed = 0_usize;
    while let Some((dir, depth)) = pending.pop() {
        listed += 1;
        if listed > MAIN_CHECKOUT_DIRECTORIES_MAX {
            break;
        }
        for name in names(&dir) {
            let path = dir.join(&name);
            if !is_real_directory(&path) {
                continue;
            }
            if is_staged_name(&name) {
                found.staged.push(path);
                continue;
            }
            if name.starts_with('.') || name == "node_modules" {
                continue;
            }
            if name == "target" && crate::auto_cleanup::has_cache_directory_tag(&path) {
                found.targets.push(path);
                continue;
            }
            if depth + 1 < MAIN_CHECKOUT_DEPTH {
                pending.push((path, depth + 1));
            } else if depth + 1 == MAIN_CHECKOUT_DEPTH {
                // The deepest level is probed, not listed.
                let target = path.join("target");
                if is_real_directory(&target)
                    && crate::auto_cleanup::has_cache_directory_tag(&target)
                {
                    found.targets.push(target);
                }
            }
        }
    }
}

/// The Cargo targets in the session scratch directories of the worktree
/// root `root`: a scratch directory's children and grandchildren carrying
/// the tag, in a container carrying the broker's marker.
pub(super) fn scratch_targets(root: &Path, found: &mut Found) {
    let container = root.join(crate::session_scratch::SCRATCH_CONTAINER);
    if !is_real_directory(&container)
        || !fs::symlink_metadata(container.join(crate::session_scratch::SCRATCH_MARKER))
            .is_ok_and(|metadata| metadata.is_file())
    {
        return;
    }
    for entry in names(&container)
        .into_iter()
        .filter(|name| {
            name.strip_prefix('s')
                .and_then(|rest| rest.chars().next())
                .is_some_and(|first| first.is_ascii_digit())
        })
        .take(SCRATCH_ENTRIES_MAX)
    {
        let entry = container.join(entry);
        if !is_real_directory(&entry) {
            continue;
        }
        for child in names(&entry) {
            let path = entry.join(&child);
            if !is_real_directory(&path) {
                continue;
            }
            if is_staged_name(&child) {
                found.staged.push(path);
            } else if crate::auto_cleanup::has_cache_directory_tag(&path) {
                found.targets.push(path);
            } else if !child.starts_with('.') && child != "node_modules" {
                for grandchild in names(&path) {
                    let inner = path.join(&grandchild);
                    if !is_real_directory(&inner) {
                        continue;
                    }
                    if is_staged_name(&grandchild) {
                        found.staged.push(inner);
                    } else if crate::auto_cleanup::has_cache_directory_tag(&inner) {
                        found.targets.push(inner);
                    }
                }
            }
        }
    }
}

/// The profile directories of a Cargo target: those holding `.fingerprint`,
/// directly (`debug`) or under a target triple (`<triple>/debug`).
pub(super) fn profiles(target: &Path) -> Vec<PathBuf> {
    // Cargo creates a profile's `.cargo-lock` before anything else in it, so
    // a directory holding only the lock is a profile being built.
    let is_profile = |path: &Path| {
        is_real_directory(&path.join(".fingerprint"))
            || fs::symlink_metadata(path.join(".cargo-lock"))
                .is_ok_and(|metadata| metadata.is_file())
    };
    let mut found = Vec::new();
    for name in names(target) {
        let path = target.join(&name);
        if !is_real_directory(&path) || is_staged_name(&name) {
            continue;
        }
        if is_profile(&path) {
            found.push(path);
            continue;
        }
        for inner in names(&path) {
            let inner = path.join(inner);
            if is_real_directory(&inner) && is_profile(&inner) {
                found.push(inner);
            }
        }
    }
    found
}
