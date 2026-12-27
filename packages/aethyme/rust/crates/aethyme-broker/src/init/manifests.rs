//! Detecting ecosystem manifests and test targets.

use super::*;

/// Whether any ecosystem manifest exists at the repository root.
///
/// Distinguishes "this repository needs no per-worktree install" (Cargo, Go)
/// from "this repository's dependencies are unknown" (nothing recognized).
/// The first is a pass; the second is a warning worth a human's attention.
pub(super) fn detects_any_manifest(main_root: &Path) -> bool {
    manifest_exists(
        main_root,
        &[
            "package.json",
            "Cargo.toml",
            "rust/Cargo.toml",
            "go.mod",
            "pyproject.toml",
            "requirements.txt",
            "uv.lock",
            "poetry.lock",
        ],
    )
}

pub(super) fn manifest_exists(main_root: &Path, candidates: &[&str]) -> bool {
    candidates.iter().any(|c| main_root.join(c).exists())
}

pub(super) fn makefile_has_test_target(main_root: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(main_root.join("Makefile")) else {
        return false;
    };
    text.lines().any(|line| {
        if line.starts_with('\t') {
            return false;
        }
        let line = line.trim_start();
        !line.starts_with('#') && line.starts_with("test:")
    })
}
