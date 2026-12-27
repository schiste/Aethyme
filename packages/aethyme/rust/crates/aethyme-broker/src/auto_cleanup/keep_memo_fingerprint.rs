//! The fingerprint that invalidates a remembered verdict.

use super::*;

/// A linked checkout's HEAD commit read from its files: the `.git` pointer,
/// then the worktree's `HEAD`, resolved against `tips` (one `for-each-ref`
/// listing) when it names a branch. `None` whenever anything is unusual, so
/// the caller falls back to Git.
pub(crate) fn head_from_checkout_files(
    worktree: &Path,
    tips: &std::collections::BTreeMap<String, String>,
) -> Option<String> {
    let pointer = read_small_regular_file(&worktree.join(".git"))?;
    let git_dir = PathBuf::from(pointer.trim().strip_prefix("gitdir:")?.trim());
    let git_dir = if git_dir.is_absolute() {
        git_dir
    } else {
        worktree.join(git_dir)
    };
    let head = read_small_regular_file(&git_dir.join("HEAD"))?;
    let head = head.trim();
    match head.strip_prefix("ref:") {
        Some(reference) => tips.get(reference.trim()).cloned(),
        None if head.len() >= 40 && head.bytes().all(|byte| byte.is_ascii_hexdigit()) => {
            Some(head.to_string())
        }
        None => None,
    }
}

fn modified_ns(path: &Path) -> String {
    std::fs::symlink_metadata(path)
        .and_then(|metadata| metadata.modified())
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or_else(|| "-".to_string(), |since| since.as_nanos().to_string())
}

/// Modification times that change when an ignored blocker is removed,
/// replaced or joined by a new top-level entry. Cheap: no Git, no walk.
pub(super) fn keep_memo_fingerprint(worktree: &Path, blockers: &[String]) -> Vec<String> {
    let mut paths = vec![String::new()];
    for blocker in blockers {
        let trimmed = blocker.trim_end_matches('/');
        paths.push(trimmed.to_string());
        if let Some((parent, _)) = trimmed.rsplit_once('/') {
            paths.push(parent.to_string());
        }
    }
    paths.sort();
    paths.dedup();
    paths
        .into_iter()
        .map(|relative| {
            let path = if relative.is_empty() {
                worktree.to_path_buf()
            } else {
                worktree.join(&relative)
            };
            format!("{relative}={}", modified_ns(&path))
        })
        .collect()
}
