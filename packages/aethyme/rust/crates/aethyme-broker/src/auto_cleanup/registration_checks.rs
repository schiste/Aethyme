//! Whether a Git registration names this checkout and its head.

use super::*;

/// Whether the admin directory `admin` is this repository's registration of
/// `worktree`: it lives in `<common>/worktrees/` and its `gitdir` file names
/// the checkout's existing `.git` file. Reads two paths; runs no Git process.
pub(super) fn registration_names_checkout(common: &Path, admin: &Path, worktree: &Path) -> bool {
    let canonical = |path: &Path| std::fs::canonicalize(path).ok();
    let Some(admin) = canonical(admin) else {
        return false;
    };
    let Some(registrations) = canonical(&common.join("worktrees")) else {
        return false;
    };
    if admin.parent() != Some(registrations.as_path()) {
        return false;
    }
    let Ok(gitdir) = std::fs::read_to_string(admin.join("gitdir")) else {
        return false;
    };
    let pointer = worktree.join(".git");
    if !std::fs::symlink_metadata(&pointer).is_ok_and(|metadata| metadata.is_file()) {
        return false;
    }
    // Relative (JJ, and Git with `worktree.useRelativePaths`) from the admin
    // directory; an absolute path replaces it in the join.
    match (canonical(&admin.join(gitdir.trim())), canonical(&pointer)) {
        (Some(named), Some(pointer)) => named == pointer,
        _ => false,
    }
}

/// Resolve `refname` (`refs/heads/...`) to a commit from the loose ref or
/// `packed-refs` in `common`. Anything else (a symbolic or malformed ref,
/// another ref backend) is `None`, which refuses the re-proof.
pub(super) fn resolve_branch_ref_in_common(common: &Path, refname: &str) -> Option<String> {
    let valid_id = |value: &str| {
        matches!(value.len(), 40 | 64)
            && value
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    };
    let branch = refname.strip_prefix("refs/heads/")?;
    if branch.is_empty()
        || Path::new(branch)
            .components()
            .any(|component| !matches!(component, std::path::Component::Normal(_)))
    {
        return None;
    }
    if let Ok(loose) = std::fs::read_to_string(common.join(refname)) {
        let loose = loose.trim();
        return valid_id(loose).then(|| loose.to_string());
    }
    let packed = std::fs::read_to_string(common.join("packed-refs")).ok()?;
    packed.lines().find_map(|line| {
        if line.starts_with('#') || line.starts_with('^') {
            return None;
        }
        let (id, name) = line.split_once(' ')?;
        (name == refname && valid_id(id)).then(|| id.to_string())
    })
}

/// What one registration's `HEAD` file says: the branch it has checked out
/// (`None` when detached) and the commit it resolves to.
pub(super) fn registration_head(common: &Path, admin: &Path) -> (Option<String>, Option<String>) {
    let Ok(head) = std::fs::read_to_string(admin.join("HEAD")) else {
        return (None, None);
    };
    let head = head.trim();
    match head.strip_prefix("ref: ") {
        Some(refname) => (
            refname.strip_prefix("refs/heads/").map(str::to_string),
            resolve_branch_ref_in_common(common, refname),
        ),
        None => (
            None,
            (matches!(head.len(), 40 | 64)
                && head
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)))
            .then(|| head.to_string()),
        ),
    }
}
