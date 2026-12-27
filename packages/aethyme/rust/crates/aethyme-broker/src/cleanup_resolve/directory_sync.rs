//! Syncing archive directories and the test-only writers.

use super::*;

#[cfg(test)]
pub(super) fn sync_archive_directories_bottom_up<S>(
    root: &Path,
    sync_directory: &S,
) -> Result<(), String>
where
    S: Fn(&Path) -> std::io::Result<()>,
{
    sync_archive_directories_bottom_up_until(root, sync_directory, None)
}

pub(super) fn sync_archive_directories_bottom_up_until<S>(
    root: &Path,
    sync_directory: &S,
    deadline: Option<Instant>,
) -> Result<(), String>
where
    S: Fn(&Path) -> std::io::Result<()>,
{
    let _span = crate::phase_telemetry::span("recovery_archive_apply_sync");
    let deadline = effective_archive_deadline(deadline);
    let mut pending = vec![(root.to_path_buf(), 0_usize)];
    let mut directories = Vec::new();
    let mut visited = 0_usize;
    while let Some((directory, depth)) = pending.pop() {
        check_archive_deadline(deadline, "archive durability scan")?;
        if depth > MAX_RECOVERY_ARCHIVE_TREE_DEPTH {
            return Err("archive directory depth exceeds the durability bound".into());
        }
        let metadata = std::fs::symlink_metadata(&directory).map_err(|error| {
            format!(
                "cannot inspect archive directory {}: {error}",
                directory.display()
            )
        })?;
        if !metadata.is_dir() || metadata.file_type().is_symlink() {
            return Err(format!(
                "archive component is not a real directory: {}",
                directory.display()
            ));
        }
        directories.push((depth, directory.clone()));
        let entries = std::fs::read_dir(&directory).map_err(|error| {
            format!(
                "cannot read archive directory {}: {error}",
                directory.display()
            )
        })?;
        for entry in entries {
            check_archive_deadline(deadline, "archive durability scan")?;
            let entry = entry.map_err(|error| format!("cannot read archive entry: {error}"))?;
            visited += 1;
            if visited > MAX_RECOVERY_ARCHIVE_TREE_ENTRIES {
                return Err("archive entry count exceeds the durability bound".into());
            }
            let path = entry.path();
            let metadata = std::fs::symlink_metadata(&path).map_err(|error| {
                format!("cannot inspect archive entry {}: {error}", path.display())
            })?;
            if metadata.is_dir() && !metadata.file_type().is_symlink() {
                pending.push((path, depth + 1));
            } else if !metadata.is_file() && !metadata.file_type().is_symlink() {
                return Err(format!(
                    "archive contains an unsupported filesystem node: {}",
                    path.display()
                ));
            }
        }
    }
    directories.sort_by_key(|(depth, _)| std::cmp::Reverse(*depth));
    for (_, directory) in directories {
        check_archive_deadline(deadline, "archive durability sync")?;
        sync_directory(&directory).map_err(|error| {
            format!(
                "cannot sync archive directory {}: {error}",
                directory.display()
            )
        })?;
    }
    Ok(())
}

/// Write every part into a fresh, real staging directory, then read each part
/// back. `Err` carries the first failure; the caller keeps the worktree.
#[cfg(test)]
pub(super) fn write_verified_archive(
    repository: &GitRepo,
    checkout: &GitRepo,
    plan: &CleanupResolvePlan,
    task: Option<&str>,
    dir: &Path,
) -> Result<(), String> {
    write_verified_archive_with_directory_sync(
        repository,
        checkout,
        plan,
        task,
        dir,
        &sync_archive_directory,
    )
}

#[cfg(test)]
fn write_verified_archive_with_directory_sync<S>(
    repository: &GitRepo,
    checkout: &GitRepo,
    plan: &CleanupResolvePlan,
    task: Option<&str>,
    dir: &Path,
    sync_directory: &S,
) -> Result<(), String>
where
    S: Fn(&Path) -> std::io::Result<()>,
{
    write_verified_archive_with_bundle_writer(
        repository,
        checkout,
        plan,
        task,
        dir,
        &RecoveryBundleWriter {
            max_bytes: MAX_RECOVERY_BUNDLE_BYTES,
            write_to: write_recovery_bundle_to_file,
        },
        sync_directory,
        None,
    )
}

pub(super) struct RecoveryBundleWriter<B> {
    pub(super) max_bytes: u64,
    pub(super) write_to: B,
}
