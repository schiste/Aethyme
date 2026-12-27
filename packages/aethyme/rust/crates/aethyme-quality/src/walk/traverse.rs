//! The repository traversal.

use super::WalkEntry;
use std::fs;
use std::path::{Path, PathBuf};

/// Equivalent of `repo_path.rglob('*')`: every entry under `root`
/// (files, dirs, symlinks), in Python's traversal order (see the
/// module docs for the exact hybrid stack/wildcard algorithm).
pub fn rglob_all(root: &Path) -> Vec<WalkEntry> {
    let mut out = Vec::new();
    // Wildcard pre-step: yield the root's children.
    yield_children(root, &mut out);
    let mut stack: Vec<PathBuf> = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue; // glob suppresses OSError
        };
        for entry in entries.flatten() {
            // Step decision: entry type WITHOUT following symlinks
            // (pathlib recurse_symlinks=False).
            let is_subdir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
            if is_subdir {
                let path = entry.path();
                yield_children(&path, &mut out);
                stack.push(path);
            }
        }
    }
    out
}

/// The `'*'` wildcard selector: append every child of `dir` in
/// `readdir` order, with follow-symlink type flags
/// (`Path.is_file()`/`is_dir()` stat semantics; broken symlinks report
/// neither).
pub(super) fn yield_children(dir: &Path, out: &mut Vec<WalkEntry>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return; // wildcard selector suppresses OSError too
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let (is_file, is_dir) = match fs::metadata(&path) {
            Ok(meta) => (meta.is_file(), meta.is_dir()),
            Err(_) => (false, false),
        };
        out.push(WalkEntry {
            path,
            is_file,
            is_dir,
        });
    }
}

/// Equivalent of `glob('**/{name}')` used only for existence checks:
/// does any entry (file OR directory — pathlib name-matches both) named
/// `name` exist under `root`? No ignore rules — the Python call sites
/// applied none.
pub fn any_entry_named(root: &Path, name: &str) -> bool {
    let mut stack: Vec<PathBuf> = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if entry.file_name().to_string_lossy() == name {
                return true;
            }
            if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                stack.push(entry.path());
            }
        }
    }
    false
}
