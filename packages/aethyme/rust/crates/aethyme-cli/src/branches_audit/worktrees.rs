//! Worktrees and whether the broker manages them.

use super::*;

/// True when `path` sits in a broker worktree container: `$AETHYME_WORKTREE_ROOT`
/// or the default `<host state>/Aethyme/worktrees/<repo>/<slug>` layout.
pub(super) fn broker_managed(path: &Path) -> bool {
    if let Some(root) = std::env::var_os("AETHYME_WORKTREE_ROOT").filter(|root| !root.is_empty())
        && path.starts_with(PathBuf::from(root))
    {
        return true;
    }
    let components: Vec<String> = path
        .components()
        .map(|component| component.as_os_str().to_string_lossy().to_lowercase())
        .collect();
    components
        .windows(2)
        .any(|pair| pair[0] == "aethyme" && pair[1] == "worktrees")
}

pub(super) fn worktrees(repo: &Path) -> Result<Vec<Value>, String> {
    let listing = git(repo, &["worktree", "list", "--porcelain"])?;
    let mut entries = Vec::new();
    for block in listing.split("\n\n") {
        let mut path = None;
        let mut head = None;
        let mut branch = None;
        let mut detached = false;
        let mut bare = false;
        let mut prunable = None;
        let mut locked = false;
        for line in block.lines() {
            let (key, value) = line.split_once(' ').unwrap_or((line, ""));
            match key {
                "worktree" => path = Some(PathBuf::from(value)),
                "HEAD" => head = Some(value.to_string()),
                "branch" => branch = value.strip_prefix("refs/heads/").map(str::to_string),
                "detached" => detached = true,
                "bare" => bare = true,
                "prunable" => prunable = Some(value.to_string()),
                "locked" => locked = true,
                _ => {}
            }
        }
        let Some(path) = path else { continue };
        let exists = path.is_dir();
        let dirty_paths = if exists && !bare {
            git(
                &path,
                &["status", "--porcelain", "--untracked-files=normal"],
            )
            .ok()
            .map(|status| status.lines().count())
        } else {
            None
        };
        entries.push(json!({
            "path": path.display().to_string(),
            "branch": branch,
            "head": head,
            "detached": detached,
            "bare": bare,
            "exists": exists,
            "dirty_paths": dirty_paths,
            "prunable": prunable,
            "locked": locked,
            "broker_managed": broker_managed(&path),
        }));
    }
    Ok(entries)
}
