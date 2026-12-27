//! Directories the detectors ignore.

use super::{WalkEntry, rglob_all};
use std::path::Path;

/// Directory names excluded by every detector (`BaseDetector`'s
/// `exclude_dirs`).
pub(super) const EXCLUDE_DIRS: [&str; 13] = [
    "node_modules",
    "__pycache__",
    ".git",
    "venv",
    ".venv",
    "dist",
    "build",
    ".pytest_cache",
    ".mypy_cache",
    "site-packages",
    ".next",
    "coverage",
    ".tox",
];

/// Ignore names inside the repository or tracked snapshot only. Keep the
/// original entry paths for reads, reporting and traversal order.
pub(crate) fn detector_entries(root: &Path) -> impl Iterator<Item = WalkEntry> {
    rglob_all(root).into_iter().filter(move |entry| {
        entry
            .path
            .strip_prefix(root)
            .is_ok_and(|relative| !should_skip_file(relative))
    })
}

/// Check all supplied components. Detectors pass repo-relative paths via
/// `detector_entries` so checkout and temporary-directory names never count.
pub fn should_skip_file(path: &Path) -> bool {
    for component in path.components() {
        let std::path::Component::Normal(name) = component else {
            continue;
        };
        let name = name.to_string_lossy();
        if EXCLUDE_DIRS.contains(&name.as_ref()) {
            return true;
        }
        if name.starts_with('.') && name != ".env.example" && name != ".env.template" {
            return true;
        }
    }
    false
}

/// Directory names the engine's `_count_files` excludes (same list as
/// `EXCLUDE_DIRS`, but WITHOUT the hidden-component rule — the Python
/// engine only intersected `parts` with the skip set).
pub fn count_files_skip(path: &Path) -> bool {
    for component in path.components() {
        let std::path::Component::Normal(name) = component else {
            continue;
        };
        if EXCLUDE_DIRS.contains(&name.to_string_lossy().as_ref()) {
            return true;
        }
    }
    false
}
