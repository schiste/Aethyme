//! Checks on a candidate's content, links and recent changes.

use super::*;

/// The archive's repository and recorded commits, once its manifest says it
/// holds nothing outside them.
pub(super) fn content_and_commits(manifest: &Value) -> Result<(PathBuf, Vec<String>), String> {
    if let Some(why) = ArchiveHolds::from_manifest(manifest).reason() {
        return Err(why);
    }
    let repository = manifest
        .get("repository")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .filter(|path| path.is_dir())
        .ok_or("its repository is gone")?;
    let mut commits: Vec<String> = ["head", "branch_tip", "checkout_branch_tip"]
        .iter()
        .filter_map(|field| manifest.get(*field).and_then(Value::as_str))
        .map(str::to_string)
        .collect();
    commits.extend(
        manifest
            .get("unlanded_commits")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_string),
    );
    if commits.is_empty() {
        return Err("it records no commit".into());
    }
    if commits
        .iter()
        .any(|commit| !commit.chars().all(|c| c.is_ascii_hexdigit()) || commit.len() < 40)
    {
        return Err("an invalid commit id".into());
    }
    Ok((repository, commits))
}

/// How [`refuse`] begins the reason for an archive whose landing could not
/// be proven either way (never counted as unlanded).
pub const UNPROVEN_PREFIX: &str = "landing not proven";

/// Whether `relative` under `root` is a plain path with no symbolic link in
/// it (the root itself is trusted: it is an exact configured path).
pub fn link_free(root: &Path, relative: &str) -> bool {
    let relative = Path::new(relative);
    if relative.as_os_str().is_empty()
        || !relative
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
    {
        return false;
    }
    let mut path = root.to_path_buf();
    for component in relative.components() {
        path.push(component);
        match fs::symlink_metadata(&path) {
            Ok(metadata) if !metadata.file_type().is_symlink() => {}
            _ => return false,
        }
    }
    true
}

/// The newest modification of an entry's top two levels (bounded), read
/// just before removal.
pub(super) fn recent_change(path: &Path) -> u64 {
    let mut newest =
        fs::symlink_metadata(path).map_or(0, |metadata| super::super::mtime_ms(&metadata));
    if let Ok(entries) = fs::read_dir(path) {
        for entry in entries.flatten().take(1000) {
            if let Ok(metadata) = fs::symlink_metadata(entry.path()) {
                newest = newest.max(super::super::mtime_ms(&metadata));
            }
        }
    }
    newest
}
