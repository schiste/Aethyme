//! Deleting a directory tree and what is set aside.

use super::*;

/// [`delete_tree`], also returning the allocated bytes of what it removed.
pub fn delete_tree_measured(
    path: &Path,
    beat: &mut dyn FnMut(),
    deadline: Option<Instant>,
) -> std::io::Result<(bool, u64)> {
    let mut removed_bytes = 0_u64;
    let mut last_beat = Instant::now();
    let mut stack = vec![(path.to_path_buf(), false)];
    while let Some((next, visited)) = stack.pop() {
        let metadata = match fs::symlink_metadata(&next) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        if metadata.is_dir() {
            if visited {
                fs::remove_dir(&next)?;
                removed_bytes = removed_bytes.saturating_add(super::super::allocated(&metadata));
            } else {
                stack.push((next.clone(), true));
                for entry in fs::read_dir(&next)?.flatten() {
                    stack.push((entry.path(), false));
                }
            }
        } else {
            // A file or a link: the link itself goes, never its target.
            fs::remove_file(&next)?;
            removed_bytes = removed_bytes.saturating_add(super::super::allocated(&metadata));
        }
        if last_beat.elapsed() >= super::super::BEAT_EVERY {
            beat();
            last_beat = Instant::now();
        }
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) && !stack.is_empty() {
            return Ok((false, removed_bytes));
        }
    }
    Ok((true, removed_bytes))
}

/// Leftovers of removals interrupted after the rename.
pub fn sweep_aside(root: &Path, beat: &mut dyn FnMut()) {
    for name in super::super::read_names(root) {
        if !name.starts_with(".aethyme-storage-evicting-") {
            continue;
        }
        crate::warn_unrecorded(
            "remove an interrupted storage eviction",
            delete_tree(&root.join(&name), beat, None).map(drop),
        );
    }
}
