//! The paths a tool call is about to write.

/// The absolute paths a tool call is about to write, when the event names
/// any. Read-only tools and tools with no path produce nothing, which is
/// how the common case stays free.
///
/// Claude Code's edit tools carry one `file_path` (or `notebook_path`).
/// Codex's `apply_patch` carries the patch text, whose `*** Update File:`,
/// `*** Add File:` and `*** Move to:` headers name every file it writes;
/// relative paths there are relative to the event's `cwd`.
pub(super) fn write_targets(event_json: &serde_json::Value) -> Vec<std::path::PathBuf> {
    let Some(tool) = event_json.get("tool_name").and_then(|tool| tool.as_str()) else {
        return Vec::new();
    };
    let Some(input) = event_json.get("tool_input") else {
        return Vec::new();
    };
    match tool {
        "Edit" | "Write" | "NotebookEdit" | "MultiEdit" => input
            .get("file_path")
            .or_else(|| input.get("notebook_path"))
            .and_then(|path| path.as_str())
            .map(|path| vec![std::path::PathBuf::from(path)])
            .unwrap_or_default(),
        "apply_patch" | "ApplyPatch" => {
            let cwd = event_json
                .get("cwd")
                .and_then(|cwd| cwd.as_str())
                .map(std::path::PathBuf::from);
            let patch = ["input", "patch", "command"]
                .iter()
                .find_map(|key| match input.get(*key) {
                    Some(serde_json::Value::String(text)) => Some(text.clone()),
                    Some(serde_json::Value::Array(parts)) => Some(
                        parts
                            .iter()
                            .filter_map(|part| part.as_str())
                            .collect::<Vec<_>>()
                            .join("\n"),
                    ),
                    _ => None,
                })
                .or_else(|| input.as_str().map(str::to_string))
                .unwrap_or_default();
            patch_targets(&patch)
                .into_iter()
                .map(|path| {
                    let path = std::path::PathBuf::from(path);
                    match (&cwd, path.is_absolute()) {
                        (Some(cwd), false) => cwd.join(path),
                        _ => path,
                    }
                })
                .collect()
        }
        _ => Vec::new(),
    }
}

/// Files an `apply_patch` envelope writes, in order, without duplicates.
fn patch_targets(patch: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for line in patch.lines() {
        let line = line.trim();
        let path = ["*** Update File:", "*** Add File:", "*** Move to:"]
            .iter()
            .find_map(|prefix| line.strip_prefix(prefix))
            .map(str::trim);
        if let Some(path) = path.filter(|path| !path.is_empty())
            && !found.iter().any(|seen| seen == path)
        {
            found.push(path.to_string());
        }
    }
    found
}

/// Make an absolute tool-call path repo-relative against the session's own
/// worktree first, then the main checkout.
///
/// Both are tried because a lease names one repo-relative path that must
/// mean the same file no matter which checkout an agent edits it from.
pub(super) fn repo_relative(
    target: &std::path::Path,
    worktree_path: &str,
    main_root: &std::path::Path,
) -> Option<String> {
    let worktree = std::path::Path::new(worktree_path);
    let relative = target
        .strip_prefix(worktree)
        .or_else(|_| target.strip_prefix(main_root))
        .ok()?;
    Some(relative.to_string_lossy().replace('\\', "/"))
}
