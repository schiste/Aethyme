//! Directories the detectors ignore.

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

/// Port of `BaseDetector.should_skip_file`. Operates on the FULL
/// (absolute) path's components, exactly like the Python
/// `file_path.parts` checks — including the quirk that a repository
/// living under a dotted directory (e.g. a `.claude/worktrees/...`
/// checkout) causes every path to be skipped. Parity first; V2 may
/// scope this to the repo-relative path.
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
