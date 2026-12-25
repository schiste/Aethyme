//! Looking for markers that protect a directory.

use super::*;

/// Whether `name` (in the directory named `parent`) is one of Aethyme's own
/// marker files, or Finder metadata, that a leftover root may hold.
fn is_marker_file(parent: Option<&str>, name: &str, path: &Path) -> bool {
    match name {
        ".DS_Store"
        | crate::broker::WORKTREE_ROOT_MARKER
        | crate::session_scratch::SCRATCH_MARKER => true,
        _ if name.starts_with(".aethyme-reclaim-plan-") && name.ends_with(".json") => true,
        _ if name.starts_with(".aethyme-finished.") => true,
        "config.toml" if parent == Some(".cargo") => {
            fs::metadata(path).is_ok_and(|metadata| metadata.len() <= 16 * 1024)
                && fs::read_to_string(path)
                    .is_ok_and(|text| text.starts_with(BROKER_CARGO_CONFIG_PREFIX))
        }
        _ => false,
    }
}

/// Scan `dir` (bounded): only markers, evidence, newest change. `None` when
/// it cannot be read completely (an unreadable entry, a non-UTF-8 name, too
/// many entries or levels).
pub fn scan_markers(dir: &Path) -> Option<MarkerScan> {
    let top = fs::symlink_metadata(dir).ok()?;
    if !top.is_dir() {
        return None;
    }
    let mut scan = MarkerScan {
        only_markers: true,
        evidence: false,
        newest_ms: super::super::mtime_ms(&top),
    };
    let mut pending = vec![(dir.to_path_buf(), 0_usize)];
    let mut seen = 0_usize;
    while let Some((next, depth)) = pending.pop() {
        let parent = next
            .file_name()
            .and_then(|name| name.to_str())
            .map(str::to_string);
        for entry in fs::read_dir(&next).ok()? {
            let entry = entry.ok()?;
            seen += 1;
            if seen > LEFTOVER_ENTRIES_MAX {
                return None;
            }
            let name = entry.file_name().into_string().ok()?;
            let path = entry.path();
            let metadata = fs::symlink_metadata(&path).ok()?;
            scan.newest_ms = scan.newest_ms.max(super::super::mtime_ms(&metadata));
            if name.starts_with(".aethyme") {
                scan.evidence = true;
            }
            if metadata.file_type().is_symlink() {
                scan.only_markers = false;
            } else if metadata.is_dir() {
                if depth + 1 > LEFTOVER_DEPTH_MAX {
                    return None;
                }
                pending.push((path, depth + 1));
            } else if !is_marker_file(parent.as_deref(), &name, &path) {
                scan.only_markers = false;
            }
        }
    }
    Some(scan)
}

pub(super) fn is_real_directory(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir())
}

/// UTF-8 names in `dir`, at most [`LISTING_MAX`], sorted.
pub(super) fn names(dir: &Path) -> Vec<String> {
    let mut found: Vec<String> = fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .take(LISTING_MAX)
                .filter_map(|entry| entry.file_name().into_string().ok())
                .collect()
        })
        .unwrap_or_default();
    found.sort();
    found
}
