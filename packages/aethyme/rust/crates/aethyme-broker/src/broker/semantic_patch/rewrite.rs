//! Finding the candidate files and applying a recipe to them.

use super::*;

pub(super) fn candidate_files(
    repo: &GitRepo,
    commit: &str,
    patterns: &[String],
) -> Result<Vec<String>, String> {
    if patterns.is_empty() || patterns.len() > MAX_FILES {
        return Err("a recipe must declare a bounded nonempty path scope".into());
    }
    let mut globs = globset::GlobSetBuilder::new();
    for pattern in patterns {
        globs.add(
            globset::GlobBuilder::new(pattern)
                .literal_separator(true)
                .build()
                .map_err(message)?,
        );
    }
    let globs = globs.build().map_err(message)?;
    let entries = repo
        .tracked_tree_files_at(commit, Instant::now() + Duration::from_secs(5))
        .map_err(message)?;
    let files: Vec<_> = entries
        .into_iter()
        .filter(|entry| {
            entry.path.ends_with(".rs")
                && !entry.path.starts_with(".aethyme/")
                && globs.is_match(&entry.path)
        })
        .collect();
    if files.is_empty() || files.len() > MAX_FILES {
        return Err("recipe scope matches no Rust files or exceeds the file limit".into());
    }
    if files
        .iter()
        .any(|entry| !matches!(entry.mode.as_str(), "100644" | "100755"))
    {
        return Err("recipe scope includes a nonregular source file".into());
    }
    Ok(files.into_iter().map(|entry| entry.path).collect())
}

pub(super) fn apply_rust_calls(
    root: &Path,
    files: Vec<String>,
    from: &str,
    to: &str,
) -> Result<(Vec<String>, usize), String> {
    let mut changed = Vec::new();
    let mut replacements = 0;
    for path in files {
        let location = root.join(&path);
        let metadata = std::fs::symlink_metadata(&location).map_err(message)?;
        if !metadata.is_file() || metadata.len() > MAX_FILE_BYTES {
            return Err(format!("unsupported source file {path:?}"));
        }
        let original = std::fs::read_to_string(&location).map_err(message)?;
        let (updated, count) = aethyme_graph_indexer::replace_rust_calls(&original, from, to)
            .map_err(|reason| format!("{path:?}: {reason}"))?;
        replacements += count;
        if replacements > MAX_REPLACEMENTS {
            return Err("recipe exceeds the replacement limit".into());
        }
        if count > 0 {
            std::fs::write(&location, updated).map_err(message)?;
            changed.push(path);
        }
    }
    if changed.is_empty() {
        return Err("recipe did not find a matching call".into());
    }
    Ok((changed, replacements))
}
