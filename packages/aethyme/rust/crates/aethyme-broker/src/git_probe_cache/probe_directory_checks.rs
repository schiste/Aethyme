//! Whether a temporary directory is a stale probe directory.

use super::*;

/// A real directory owned by this user, untouched for `min_age`, holding
/// nothing but what `porcelain_probe` creates. A prefixed directory may hold
/// a subset (a probe killed while preparing); a legacy `.tmp*` directory has
/// no distinctive name, so it must hold exactly the three entries, each of
/// exactly the kind the probe makes, and `repo` nothing but `.git` and the
/// probe file.
#[cfg(unix)]
pub(super) fn is_stale_probe_directory(
    path: &Path,
    legacy: bool,
    now: SystemTime,
    min_age: Duration,
) -> bool {
    use std::os::unix::fs::MetadataExt as _;

    let uid = effective_uid();
    let owned_dir = |path: &Path| {
        std::fs::symlink_metadata(path)
            .is_ok_and(|metadata| metadata.is_dir() && metadata.uid() == uid)
    };
    let Ok(metadata) = std::fs::symlink_metadata(path) else {
        return false;
    };
    if !metadata.is_dir() || metadata.uid() != uid {
        return false;
    }
    let old_enough = |modified: std::io::Result<SystemTime>| {
        modified
            .ok()
            .and_then(|modified| now.duration_since(modified).ok())
            .is_some_and(|age| age >= min_age)
    };
    if !old_enough(metadata.modified()) {
        return false;
    }
    let Some(children) = child_names(path, 4) else {
        return false;
    };
    const SHAPE: [&str; 3] = ["empty-gitconfig", "empty-template", "repo"];
    if legacy {
        if children != SHAPE {
            return false;
        }
    } else if !children.iter().all(|name| SHAPE.contains(&name.as_str())) {
        return false;
    }
    for name in &children {
        let child = path.join(name);
        let Ok(child_metadata) = std::fs::symlink_metadata(&child) else {
            return false;
        };
        if child_metadata.uid() != uid || !old_enough(child_metadata.modified()) {
            return false;
        }
        let shaped = match name.as_str() {
            "empty-gitconfig" => child_metadata.is_file() && child_metadata.len() == 0,
            "empty-template" => {
                owned_dir(&child) && child_names(&child, 1).is_some_and(|c| c.is_empty())
            }
            "repo" => {
                owned_dir(&child)
                    && child_names(&child, 2).is_some_and(|inner| {
                        inner
                            .iter()
                            .all(|entry| entry == ".git" || entry == "probe.txt")
                    })
                    && is_probe_git_directory(&child.join(".git"), uid)
            }
            _ => false,
        };
        if !shaped {
            return false;
        }
    }
    true
}

/// What `git init --template=<empty>` and the probe's two commits leave in
/// `.git`. Absent is fine (a probe killed before `init`); anything else --
/// hooks, a worktree link, a symlink -- is not a probe's repository.
#[cfg(unix)]
fn is_probe_git_directory(git: &Path, uid: u32) -> bool {
    use std::os::unix::fs::MetadataExt as _;

    const PROBE_GIT_ENTRIES: [&str; 8] = [
        "COMMIT_EDITMSG",
        "HEAD",
        "config",
        "index",
        "logs",
        "objects",
        "refs",
        "description",
    ];
    let metadata = match std::fs::symlink_metadata(git) {
        Ok(metadata) => metadata,
        Err(error) => return error.kind() == std::io::ErrorKind::NotFound,
    };
    if !metadata.is_dir() || metadata.uid() != uid {
        return false;
    }
    let Some(entries) = child_names(git, PROBE_GIT_ENTRIES.len()) else {
        return false;
    };
    entries.iter().all(|name| {
        PROBE_GIT_ENTRIES.contains(&name.as_str())
            && std::fs::symlink_metadata(git.join(name))
                .is_ok_and(|entry| !entry.file_type().is_symlink() && entry.uid() == uid)
    })
}

/// Sorted names of `dir`'s entries, or `None` when it cannot be read or holds
/// more than `limit`.
#[cfg(unix)]
fn child_names(dir: &Path, limit: usize) -> Option<Vec<String>> {
    let mut names = Vec::new();
    for entry in std::fs::read_dir(dir).ok()? {
        let name = entry.ok()?.file_name().into_string().ok()?;
        names.push(name);
        if names.len() > limit {
            return None;
        }
    }
    names.sort();
    Some(names)
}
