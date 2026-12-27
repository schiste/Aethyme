//! Listing child directories and old files.

use super::*;

/// The real directories directly inside `root`, sorted, skipping links and
/// the janitor's own aside entries.
pub fn child_directories(root: &Path) -> Vec<(String, PathBuf)> {
    let mut children: Vec<(String, PathBuf)> = fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let path = entry.path();
            let metadata = fs::symlink_metadata(&path).ok()?;
            (metadata.is_dir() && !name.starts_with(ASIDE_PREFIX)).then_some((name, path))
        })
        .collect();
    children.sort();
    children
}

/// Old files under each child of `root` (one candidate per child holding
/// any): `~/Library/Caches/*` and `~/.cargo/registry/cache/*`.
pub fn old_files_per_child(
    rule: RuleId,
    root: &Path,
    cutoff_ms: u64,
    deadline: Instant,
    excluded: &dyn Fn(&str, &Path) -> Option<&'static str>,
    out: &mut Discovery,
) {
    for (name, path) in child_directories(root) {
        if let Some(reason) = excluded(&name, &path) {
            out.skip(rule, &path, reason);
            continue;
        }
        match walk(&path, cutoff_ms, deadline, WALK_ENTRY_LIMIT, &no_protection) {
            Ok(walked) if !walked.old_files.is_empty() => out.candidates.push(Candidate {
                rule,
                root: root.to_path_buf(),
                path,
                bytes: walked.old_bytes,
                files: walked.old_files.len() as u64,
                cutoff_ms,
                removal: Removal::Files(walked.old_files),
            }),
            Ok(_) => {}
            Err(stop) => {
                out.deadline_hit |= stop == WalkStop::Deadline;
                out.skip(rule, &path, stop.reason());
                if stop == WalkStop::Deadline {
                    return;
                }
            }
        }
    }
}

/// The newest change among an entry and its direct children (bounded): the
/// recency of a directory whose contents are rewritten as a unit (an Xcode
/// project's DerivedData, an extracted crate, a git checkout revision).
pub fn shallow_recency(path: &Path) -> Option<u64> {
    let mut newest = mtime_ms(&fs::symlink_metadata(path).ok()?);
    for entry in fs::read_dir(path)
        .into_iter()
        .flatten()
        .flatten()
        .take(1000)
    {
        if let Ok(metadata) = fs::symlink_metadata(entry.path()) {
            newest = newest.max(mtime_ms(&metadata));
        }
    }
    Some(newest)
}
