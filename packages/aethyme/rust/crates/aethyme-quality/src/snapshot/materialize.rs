//! Copying the tracked files into a private snapshot.

use super::{
    GeneratedFiles, TrackedSnapshot, git_root, is_generated, is_safe_relative_path,
    is_vendored_path, linguist_generated_paths, split_nul_paths,
};
use crate::util::uuid4;
use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::process::Command;

impl TrackedSnapshot {
    pub fn materialize(repo_path: &Path) -> Result<Self, String> {
        Self::materialize_with(repo_path, GeneratedFiles::Exclude)
    }

    pub fn materialize_with(repo_path: &Path, generated: GeneratedFiles) -> Result<Self, String> {
        let source_root = git_root(repo_path)?;
        let output = Command::new("git")
            .arg("-C")
            .arg(&source_root)
            .args(["ls-files", "-z", "--cached"])
            .output()
            .map_err(|error| format!("could not list tracked files: {error}"))?;
        if !output.status.success() {
            return Err(format!(
                "could not list tracked files: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }

        let tracked_paths = split_nul_paths(&output.stdout)?;
        let attribute_generated = match generated {
            GeneratedFiles::Exclude => linguist_generated_paths(&source_root, &output.stdout)?,
            GeneratedFiles::Include => HashSet::new(),
        };
        let materialized_root = std::env::temp_dir().join(format!(
            "aethyme-quality-snapshot-{}-{}",
            std::process::id(),
            uuid4()
        ));
        create_private_dir(&materialized_root)
            .map_err(|error| format!("could not create quality snapshot: {error}"))?;

        let mut snapshot = Self {
            source_root,
            materialized_root,
            tracked_file_count: tracked_paths.len(),
            relevant_file_count: 0,
            excluded_vendored_count: 0,
            excluded_generated_count: 0,
            excluded_non_regular_count: 0,
            relative_paths: Vec::new(),
        };

        for relative in tracked_paths {
            if !is_safe_relative_path(&relative) {
                snapshot.excluded_non_regular_count += 1;
                continue;
            }
            if is_vendored_path(&relative) {
                snapshot.excluded_vendored_count += 1;
                continue;
            }
            let source = snapshot.source_root.join(&relative);
            let Ok(metadata) = fs::symlink_metadata(&source) else {
                snapshot.excluded_non_regular_count += 1;
                continue;
            };
            if !metadata.file_type().is_file() {
                snapshot.excluded_non_regular_count += 1;
                continue;
            }
            let bytes = fs::read(&source).map_err(|error| {
                format!(
                    "could not read tracked file {}: {error}",
                    relative.display()
                )
            })?;
            if generated == GeneratedFiles::Exclude
                && (attribute_generated.contains(&relative) || is_generated(&relative, &bytes))
            {
                snapshot.excluded_generated_count += 1;
                continue;
            }
            write_copy(&snapshot.materialized_root, &relative, &bytes)?;
            snapshot.relative_paths.push(relative);
        }
        snapshot.relative_paths.sort();
        snapshot.relevant_file_count = snapshot.relative_paths.len();
        Ok(snapshot)
    }
}

/// Writes the snapshot's copy of the tracked file `relative` under `root`.
pub(super) fn write_copy(root: &Path, relative: &Path, bytes: &[u8]) -> Result<(), String> {
    let destination = root.join(relative);
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent).map_err(|error| {
            format!(
                "could not create snapshot directory {}: {error}",
                parent.display()
            )
        })?;
    }
    fs::write(&destination, bytes).map_err(|error| {
        format!(
            "could not materialize tracked file {}: {error}",
            relative.display()
        )
    })
}

/// Creates `path` for its owner only. An existing path is an error, so the
/// snapshot never lands in a directory somebody else prepared.
pub(super) fn create_private_dir(path: &Path) -> std::io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(path)
}
