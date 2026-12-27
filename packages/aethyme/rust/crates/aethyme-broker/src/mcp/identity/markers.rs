use super::*;

pub(super) fn stat_marker(path: &Path) -> String {
    path.metadata()
        .map(|metadata| {
            format!(
                "{}:{}.{}",
                metadata.len(),
                metadata.mtime(),
                metadata.mtime_nsec()
            )
        })
        .unwrap_or_else(|_| "-".into())
}

/// HEAD, index stat and source directory stat, read from files: no Git.
pub(super) fn git_marker(path: &Path) -> Option<String> {
    let root = path.ancestors().find(|dir| dir.join(".git").exists())?;
    let dot_git = root.join(".git");
    let git_dir = if dot_git.is_dir() {
        dot_git
    } else {
        let text = std::fs::read_to_string(&dot_git).ok()?;
        let named = PathBuf::from(text.strip_prefix("gitdir:")?.trim());
        if named.is_absolute() {
            named
        } else {
            root.join(named)
        }
    };
    let common_dir = match std::fs::read_to_string(git_dir.join("commondir")) {
        Ok(text) => {
            let named = PathBuf::from(text.trim());
            if named.is_absolute() {
                named
            } else {
                git_dir.join(named)
            }
        }
        Err(_) => git_dir.clone(),
    };
    let head = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
    let head = head.trim();
    let commit = match head.strip_prefix("ref: ") {
        Some(reference) => std::fs::read_to_string(common_dir.join(reference))
            .or_else(|_| std::fs::read_to_string(git_dir.join(reference)))
            .map(|oid| oid.trim().to_string())
            .unwrap_or_else(|_| format!("packed:{}", stat_marker(&common_dir.join("packed-refs")))),
        None => head.to_string(),
    };
    Some(format!(
        "{}|{commit}|{}|{}",
        root.display(),
        stat_marker(&git_dir.join("index")),
        stat_marker(path)
    ))
}
