//! The `worktree list --porcelain` format.

use super::*;

pub(in super::super) fn parse_worktree_porcelain_z(
    output: &[u8],
) -> Result<Vec<GitWorktreeInfo>, GitError> {
    let mut entries = Vec::new();
    let mut record = Vec::new();
    for field in output.split(|byte| *byte == 0) {
        if field.is_empty() {
            if !record.is_empty() {
                entries.push(parse_worktree_record(&record)?);
                record.clear();
            }
        } else {
            record.push(field);
        }
    }
    if !record.is_empty() {
        entries.push(parse_worktree_record(&record)?);
    }
    if entries.is_empty() {
        return Err(GitError::WorktreeListParse {
            reason: "Git returned no worktree records".into(),
        });
    }
    Ok(entries)
}

fn parse_worktree_record(fields: &[&[u8]]) -> Result<GitWorktreeInfo, GitError> {
    let mut path = None;
    let mut head = None;
    let mut branch = None;
    let mut detached = false;
    let mut bare = false;
    let mut locked = false;
    let mut lock_reason = None;
    let mut prunable = false;
    let mut prunable_reason = None;

    for field in fields {
        if let Some(value) = field.strip_prefix(b"worktree ") {
            if path.is_some() || value.is_empty() {
                return Err(GitError::WorktreeListParse {
                    reason: "record has a duplicate or empty worktree path".into(),
                });
            }
            path = Some(worktree_path_from_bytes(value));
        } else if let Some(value) = field.strip_prefix(b"HEAD ") {
            head = Some(String::from_utf8_lossy(value).into_owned());
        } else if let Some(value) = field.strip_prefix(b"branch ") {
            branch = Some(String::from_utf8_lossy(value).into_owned());
        } else if *field == b"detached" {
            detached = true;
        } else if *field == b"bare" {
            bare = true;
        } else if *field == b"locked" {
            locked = true;
        } else if let Some(value) = field.strip_prefix(b"locked ") {
            locked = true;
            lock_reason = Some(String::from_utf8_lossy(value).into_owned());
        } else if *field == b"prunable" {
            prunable = true;
        } else if let Some(value) = field.strip_prefix(b"prunable ") {
            prunable = true;
            prunable_reason = Some(String::from_utf8_lossy(value).into_owned());
        }
        // Unknown fields are reserved for forward-compatible Git extensions.
    }

    let path = path.ok_or_else(|| GitError::WorktreeListParse {
        reason: "record is missing its worktree path".into(),
    })?;
    Ok(GitWorktreeInfo {
        path,
        head,
        branch,
        detached,
        bare,
        locked,
        lock_reason,
        prunable,
        prunable_reason,
    })
}

fn worktree_path_from_bytes(path: &[u8]) -> PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        PathBuf::from(std::ffi::OsString::from_vec(path.to_vec()))
    }
    #[cfg(not(unix))]
    {
        PathBuf::from(String::from_utf8_lossy(path).into_owned())
    }
}
