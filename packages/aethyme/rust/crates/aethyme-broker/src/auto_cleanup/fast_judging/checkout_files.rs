//! Reading a checkout's head and file state without Git.

use super::*;

/// A linked checkout's Git administrative directory and common directory,
/// read from its `.git` file and `commondir`, without Git. `None` for a
/// checkout whose pointer is not a `gitdir:` file or does not read cleanly.
pub(super) fn checkout_admin_dirs(worktree: &Path) -> Option<(PathBuf, PathBuf)> {
    let pointer = std::fs::read_to_string(worktree.join(".git")).ok()?;
    let target = pointer.trim().strip_prefix("gitdir:")?.trim();
    if target.is_empty() {
        return None;
    }
    let admin = worktree.join(target);
    let common = match std::fs::read_to_string(admin.join("commondir")) {
        Ok(text) => admin.join(text.trim()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => admin.clone(),
        Err(_) => return None,
    };
    Some((admin, common))
}

/// The commit a checkout's HEAD names, read from its `HEAD` file and the
/// loose or packed branch ref, without Git. `None` whenever the files do not
/// say it plainly (another ref backend, a symbolic or malformed ref), which
/// only ever makes the memo miss.
pub(crate) fn checkout_head_from_files(worktree: &Path) -> Option<String> {
    let (admin, common) = checkout_admin_dirs(worktree)?;
    registration_head(&common, &admin).1
}

/// Modification time (ns) and length of `path`, `-` when it does not exist
/// or cannot be read. Never follows a link.
pub(super) fn file_state(path: &Path) -> String {
    std::fs::symlink_metadata(path)
        .ok()
        .and_then(|metadata| {
            let modified = metadata
                .modified()
                .ok()?
                .duration_since(std::time::UNIX_EPOCH)
                .ok()?;
            Some(format!("{}:{}", modified.as_nanos(), metadata.len()))
        })
        .unwrap_or_else(|| "-".to_string())
}
