use super::*;

pub(super) fn git_tree_identity(
    repository: &crate::GitRepo,
    path: &Path,
    limits: &Limits,
) -> Result<String, String> {
    let root = repository
        .root()
        .canonicalize()
        .map_err(|error| error.to_string())?;
    let canonical = path.canonicalize().map_err(|error| error.to_string())?;
    let relative = canonical
        .strip_prefix(&root)
        .map_err(|_| format!("{} is outside {}", canonical.display(), root.display()))?;
    // A literal pathspec: no glob or magic in the source path widens it.
    let pathspec = if relative.as_os_str().is_empty() {
        ":(literal).".to_string()
    } else {
        format!(":(literal){}", relative.to_string_lossy())
    };
    let index = repository
        .index_entries_under(&pathspec)
        .map_err(|error| error.to_string())?;
    let index_entries = index
        .split(|byte| *byte == 0)
        .filter(|r| !r.is_empty())
        .count();
    if index_entries > limits.max_files {
        return Err(too_large(path, limits));
    }
    if crate::git::git_is_hardened() {
        return hardened_git_tree_identity(repository, &root, &pathspec, &index, path, limits);
    }
    let status = repository
        .status_entries_under(&pathspec)
        .map_err(|error| error.to_string())?;
    if index.is_empty() && status.is_empty() {
        // Nothing tracked and nothing visible: an ignored directory (build
        // output, a temporary directory inside a checkout). Git says nothing
        // about its content, so hash the files.
        return walk_tree_identity(path, limits);
    }
    let mut hasher = Sha256::new();
    hasher.update(b"git-v1\0");
    hasher.update(&index);
    hasher.update(b"\0status\0");
    let mut records = status
        .split(|byte| *byte == 0)
        .filter(|record| !record.is_empty());
    let mut changed_files = 0usize;
    let mut changed_bytes = 0u64;
    while let Some(record) = records.next() {
        if record.len() < 4 {
            continue;
        }
        let (state, changed) = (&record[..2], &record[3..]);
        hasher.update(state);
        hasher.update(changed);
        hasher.update(b"\0");
        if matches!(state[0], b'R' | b'C')
            && let Some(origin) = records.next()
        {
            hasher.update(origin);
            hasher.update(b"\0");
        }
        let file = root.join(String::from_utf8_lossy(changed).as_ref());
        changed_files += 1;
        changed_bytes =
            changed_bytes.saturating_add(file.symlink_metadata().map(|m| m.len()).unwrap_or(0));
        if index_entries + changed_files > limits.max_files || changed_bytes > limits.max_bytes {
            return Err(too_large(path, limits));
        }
        hasher.update(content_digest(&file).as_bytes());
        hasher.update(b"\0");
    }
    Ok(format!("{:x}", hasher.finalize()))
}

/// The identity of a checkout for a process that must not run anything the
/// checkout configures. `git status` runs the clean filters of the
/// repository's configuration and attributes (`.git/config`,
/// `.git/info/attributes`, `.gitattributes`) to compare a changed file with
/// the index, and no `-c` flag disables a filter driver generically. So this
/// route asks Git only what never runs a driver: the index (`ls-files -s`)
/// and the untracked, not ignored files (`ls-files -o`). It then hashes
/// every file's bytes itself, with no filter, comparing nothing with the
/// index. A bigger read than `status`, and the cache absorbs it.
pub(super) fn hardened_git_tree_identity(
    repository: &crate::GitRepo,
    root: &Path,
    pathspec: &str,
    index: &[u8],
    path: &Path,
    limits: &Limits,
) -> Result<String, String> {
    let untracked = repository
        .untracked_files_under(pathspec)
        .map_err(|error| error.to_string())?;
    if index.is_empty() && untracked.is_empty() {
        return walk_tree_identity(path, limits);
    }
    // `<mode> <object> <stage>\t<path>`, one record per stage of a path.
    let mut tracked: Vec<&[u8]> = index
        .split(|byte| *byte == 0)
        .filter_map(|record| {
            let tab = record.iter().position(|byte| *byte == b'\t')?;
            Some(&record[tab + 1..])
        })
        .collect();
    tracked.dedup();
    let untracked: Vec<&[u8]> = untracked
        .split(|byte| *byte == 0)
        .filter(|record| !record.is_empty())
        .collect();
    let mut hasher = Sha256::new();
    hasher.update(b"git-v2\0");
    hasher.update(index);
    hasher.update(b"\0files\0");
    let mut bytes = 0u64;
    let mut files = 0usize;
    for relative in tracked.into_iter().chain(untracked) {
        files += 1;
        let file = root.join(String::from_utf8_lossy(relative).as_ref());
        bytes = bytes.saturating_add(file.symlink_metadata().map(|m| m.len()).unwrap_or(0));
        if files > limits.max_files || bytes > limits.max_bytes {
            return Err(too_large(path, limits));
        }
        hasher.update(relative);
        hasher.update(b"\0");
        hasher.update(content_digest(&file).as_bytes());
        hasher.update(b"\0");
    }
    Ok(format!("{:x}", hasher.finalize()))
}
