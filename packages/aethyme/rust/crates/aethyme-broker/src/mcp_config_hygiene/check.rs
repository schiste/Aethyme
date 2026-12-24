use super::*;

pub(super) fn check_entry(
    inputs: &Inputs,
    file: &Path,
    entry: &ServerEntry,
    findings: &mut Vec<McpConfigFinding>,
) {
    let mut fields: Vec<(String, &str)> = Vec::new();
    if let Some(cwd) = &entry.cwd {
        fields.push(("cwd".into(), cwd));
    }
    if let Some(command) = &entry.command {
        fields.push(("command".into(), command));
    }
    for (index, arg) in entry.args.iter().enumerate() {
        fields.push((format!("args[{index}]"), arg));
    }
    for (field, raw) in fields {
        // `--flag=/abs/path` carries its path after the first `=`.
        let value = raw.split_once('=').map_or(raw, |(flag, rest)| {
            if flag.starts_with('-') && rest.starts_with('/') {
                rest
            } else {
                raw
            }
        });
        if !value.starts_with('/') {
            continue;
        }
        let path = Path::new(value);
        let exists = std::fs::symlink_metadata(path).is_ok();
        let location = session_location(inputs, path);
        if !exists || location.is_some() {
            findings.push(McpConfigFinding {
                server: entry.name.clone(),
                config_file: file.display().to_string(),
                scope: entry.scope.clone(),
                field,
                path: value.to_string(),
                exists,
                inside_session_worktree: location.is_some(),
                owner: location.flatten(),
            });
        }
    }
}

/// `Some(owner)` when `path` is inside a session worktree location.
pub(super) fn session_location(inputs: &Inputs, path: &Path) -> Option<Option<String>> {
    let resolved = resolve_lenient(path);
    for (worktree, id) in &inputs.sessions {
        if inside(path, &resolved, worktree) {
            return Some(Some(format!("session {id}")));
        }
    }
    for container in &inputs.containers {
        if inside(path, &resolved, container) {
            let owner = resolve_lenient(container);
            let key = resolved
                .strip_prefix(&owner)
                .ok()
                .or_else(|| path.strip_prefix(container).ok())
                .and_then(|rest| rest.components().next())
                .map(|part| part.as_os_str().to_string_lossy().into_owned());
            return Some(
                key.filter(|key| !key.is_empty())
                    .map(|key| format!("session worktree of repository {key}")),
            );
        }
    }
    None
}

pub(super) fn inside(path: &Path, resolved: &Path, root: &Path) -> bool {
    path.starts_with(root) || resolved.starts_with(resolve_lenient(root))
}

/// Canonicalize the longest existing ancestor and re-append the rest, so a
/// removed worktree still compares equal through a symlinked parent.
pub(super) fn resolve_lenient(path: &Path) -> PathBuf {
    let mut missing = Vec::new();
    let mut cursor = path;
    loop {
        if let Ok(real) = cursor.canonicalize() {
            return missing.iter().rev().fold(real, |acc, part| acc.join(part));
        }
        match (cursor.parent(), cursor.file_name()) {
            (Some(parent), Some(name)) => {
                missing.push(name.to_os_string());
                cursor = parent;
            }
            _ => return path.to_path_buf(),
        }
    }
}
