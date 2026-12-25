//! Whether a generated file is still as its tool wrote it.

use super::*;

/// The nearest enclosing build-output directory of an ignored path, as
/// `(relative_dir, is_cargo_target)`.
pub(super) fn enclosing_regenerable(
    worktree: &Path,
    relative: &str,
    policy: &AutoCleanupPolicy,
) -> Option<(String, bool)> {
    let components = relative
        .trim_end_matches('/')
        .split('/')
        .collect::<Vec<_>>();
    (1..=components.len()).find_map(|depth| {
        let prefix = components[..depth].join("/");
        regenerable_dir(worktree, &prefix, policy).map(|cargo| (prefix, cargo))
    })
}

/// Entries a directory of generated artifacts may hold before cleanup stops
/// looking and preserves it. Aethyme writes a few dozen such files.
const GENERATED_DIRECTORY_ENTRY_LIMIT: usize = 256;

/// Whether `relative` is a regular file whose bytes equal what an Aethyme
/// writer produces at that path, by [`aethyme_enhance::deploy::generated_artifact_contents`].
fn unmodified_generated_file(
    worktree: &Path,
    relative: &str,
    metadata: &std::fs::Metadata,
) -> bool {
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return false;
    }
    let candidates = aethyme_enhance::deploy::generated_artifact_contents(relative);
    // Compare lengths first so an unrelated large file is never read.
    if !candidates
        .iter()
        .any(|content| content.len() as u64 == metadata.len())
    {
        return false;
    }
    std::fs::read(worktree.join(relative)).is_ok_and(|bytes| {
        candidates
            .iter()
            .any(|content| content.as_bytes() == bytes.as_slice())
    })
}

/// Whether an ignored path is provably Aethyme's own unmodified output: a
/// generated file with its exact bytes, or a directory Aethyme may create
/// whose every entry is such a file, a nested directory of the same kind, or
/// Finder metadata. Symlinks, special files, unreadable entries and anything
/// past [`GENERATED_DIRECTORY_ENTRY_LIMIT`] are not proven.
pub(super) fn unmodified_generated_artifact(
    worktree: &Path,
    relative: &str,
    metadata: &std::fs::Metadata,
) -> bool {
    if metadata.file_type().is_symlink() {
        return false;
    }
    if !metadata.is_dir() {
        return unmodified_generated_file(worktree, relative, metadata);
    }
    if !aethyme_enhance::deploy::may_hold_generated_artifacts(relative) {
        return false;
    }
    let mut pending = vec![relative.to_string()];
    let mut examined = 0_usize;
    while let Some(directory) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(worktree.join(&directory)) else {
            return false;
        };
        for entry in entries {
            examined += 1;
            if examined > GENERATED_DIRECTORY_ENTRY_LIMIT {
                return false;
            }
            let Ok(entry) = entry else {
                return false;
            };
            let Some(name) = entry.file_name().to_str().map(str::to_string) else {
                return false;
            };
            let child = format!("{directory}/{name}");
            let Ok(child_metadata) = std::fs::symlink_metadata(entry.path()) else {
                return false;
            };
            let disposable = if child_metadata.file_type().is_symlink() {
                false
            } else if child_metadata.is_dir() {
                let nested = aethyme_enhance::deploy::may_hold_generated_artifacts(&child);
                if nested {
                    pending.push(child);
                }
                nested
            } else {
                (child_metadata.is_file() && name == ".DS_Store")
                    || unmodified_generated_file(worktree, &child, &child_metadata)
            };
            if !disposable {
                return false;
            }
        }
    }
    true
}
