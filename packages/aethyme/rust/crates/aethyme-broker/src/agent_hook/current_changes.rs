//! Read what another session's worktree holds for a path now.

use super::*;

/// Fill in [`Candidate::changed`] for every candidate whose answer is not
/// cached, reading each other worktree's current state in parallel.
///
/// One Git process per uncached session (two for a file Git does not
/// track), all at once, so the wall-clock cost is about one process
/// however many sessions are live. The answer is cached by the file's
/// stamp and the session's base, which together determine it: a commit
/// does not change a working-tree diff against the base, and a write to
/// the file changes the stamp.
pub(super) fn resolve_current_changes(
    candidates: &mut [Candidate<'_>],
    path: &str,
    cache: &mut ChangeCache,
) {
    let mut pending: Vec<&mut Candidate<'_>> = Vec::new();
    for candidate in candidates.iter_mut() {
        if candidate.claimed.is_some() {
            // Announced either way; the diff is read only if it is described.
            continue;
        }
        match candidate.cache_key(path).and_then(|key| cache.get(&key)) {
            Some(changed) => candidate.changed = Some(changed),
            None if candidate.base.is_some() => pending.push(candidate),
            None => {}
        }
    }
    std::thread::scope(|scope| {
        for candidate in pending.iter_mut() {
            scope.spawn(move || {
                let base = candidate.base.as_deref().unwrap_or("HEAD");
                let (changed, diff) = current_change(&candidate.session.worktree_path, base, path);
                candidate.changed = changed;
                candidate.diff = diff;
            });
        }
    });
    for candidate in pending {
        if let (Some(changed), Some(key)) = (candidate.changed, candidate.cache_key(path)) {
            cache.insert(key, changed);
        }
    }
}

/// Whether `path` in `worktree` differs from `base` right now, committed or
/// not, and the zero-context diff when it is a tracked change.
fn current_change(worktree: &str, base: &str, path: &str) -> (Option<bool>, Option<String>) {
    let repo = crate::GitRepo::at_known_root(std::path::Path::new(worktree));
    let Ok(diff) = repo.working_zero_context_diff(base, path) else {
        return (None, None);
    };
    if !diff.trim().is_empty() {
        return (Some(true), Some(diff));
    }
    if !std::path::Path::new(worktree).join(path).exists() {
        return (Some(false), None);
    }
    (repo.path_is_untracked(path).ok(), None)
}

/// "<mtime-ns>:<len>" of `path` in another session's worktree, or "absent".
/// Changes whenever that session writes the file, which is what makes a
/// moved change announce again.
pub(super) fn file_stamp(worktree: &str, path: &str) -> String {
    std::fs::metadata(std::path::Path::new(worktree).join(path))
        .ok()
        .map(|metadata| {
            let modified = metadata
                .modified()
                .ok()
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|since| since.as_nanos())
                .unwrap_or(0);
            format!("{modified}:{}", metadata.len())
        })
        .unwrap_or_else(|| "absent".to_string())
}
