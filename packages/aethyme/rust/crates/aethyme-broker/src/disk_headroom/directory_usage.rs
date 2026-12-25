//! Measuring a directory without following links.

use super::*;

/// Whether a walk meets this filesystem object for the first time.
///
/// Only an object that can be reached twice is remembered: a directory, or a
/// file with more than one hard link. A single-link file is met once by
/// construction, so remembering it would cost memory per file (about 50 MB per
/// million) for nothing.
fn first_visit(
    seen: &mut std::collections::HashSet<(u64, u64)>,
    metadata: &std::fs::Metadata,
) -> bool {
    use std::os::unix::fs::MetadataExt;
    if metadata.is_dir() || metadata.nlink() > 1 {
        seen.insert((metadata.dev(), metadata.ino()))
    } else {
        true
    }
}

/// Measure one path without following symlinks. Directories and symlinks
/// consume inodes too; only regular-file lengths contribute bytes.
pub(crate) fn directory_usage_without_following_links(
    path: &std::path::Path,
) -> std::io::Result<DirectoryUsage> {
    let _span = crate::phase_telemetry::span("size_walk");
    fn visit(
        path: &std::path::Path,
        usage: &mut DirectoryUsage,
        seen: &mut std::collections::HashSet<(u64, u64)>,
        deadline: Option<std::time::Instant>,
    ) -> std::io::Result<()> {
        if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "directory measurement budget expired",
            ));
        }
        let metadata = std::fs::symlink_metadata(path)?;
        let first_link = first_visit(seen, &metadata);
        if first_link {
            usage.inodes = usage.inodes.saturating_add(1);
        }
        // Preserve the established logical byte total for hard-linked paths;
        // inode accounting deduplicates the shared filesystem object.
        if metadata.is_file() {
            usage.bytes = usage.bytes.saturating_add(metadata.len());
        }
        if metadata.is_dir() && first_link {
            for entry in std::fs::read_dir(path)? {
                visit(&entry?.path(), usage, seen, deadline)?;
            }
        }
        Ok(())
    }

    let mut usage = DirectoryUsage::default();
    visit(
        path,
        &mut usage,
        &mut std::collections::HashSet::new(),
        None,
    )?;
    Ok(usage)
}

/// Best-effort counterpart for status reports: inaccessible entries are
/// skipped while the rest of the tree remains useful.
pub(crate) fn directory_usage_best_effort(path: &std::path::Path) -> DirectoryUsage {
    fn visit(
        path: &std::path::Path,
        usage: &mut DirectoryUsage,
        seen: &mut std::collections::HashSet<(u64, u64)>,
    ) {
        let Ok(metadata) = std::fs::symlink_metadata(path) else {
            return;
        };
        let first_link = first_visit(seen, &metadata);
        if first_link {
            usage.inodes = usage.inodes.saturating_add(1);
        }
        // Preserve the established logical byte total for hard-linked paths;
        // inode accounting deduplicates the shared filesystem object.
        if metadata.is_file() {
            usage.bytes = usage.bytes.saturating_add(metadata.len());
        }
        if metadata.is_dir() && first_link {
            let Ok(entries) = std::fs::read_dir(path) else {
                return;
            };
            for entry in entries.flatten() {
                visit(&entry.path(), usage, seen);
            }
        }
    }

    let mut usage = DirectoryUsage::default();
    visit(path, &mut usage, &mut std::collections::HashSet::new());
    usage
}

/// Measure a tree, returning neither partial bytes nor partial inode counts
/// when the caller's budget expires.
pub(crate) fn directory_usage_bounded(
    path: &std::path::Path,
    deadline: std::time::Instant,
) -> Option<DirectoryUsage> {
    let _span = crate::phase_telemetry::span("size_walk");
    fn visit(
        path: &std::path::Path,
        usage: &mut DirectoryUsage,
        seen: &mut std::collections::HashSet<(u64, u64)>,
        deadline: std::time::Instant,
    ) -> std::io::Result<()> {
        if std::time::Instant::now() >= deadline {
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "directory measurement budget expired",
            ));
        }
        let metadata = std::fs::symlink_metadata(path)?;
        let first_link = first_visit(seen, &metadata);
        if first_link {
            usage.inodes = usage.inodes.saturating_add(1);
        }
        // Preserve the established logical byte total for hard-linked paths;
        // inode accounting deduplicates the shared filesystem object.
        if metadata.is_file() {
            usage.bytes = usage.bytes.saturating_add(metadata.len());
        }
        if metadata.is_dir() && first_link {
            for entry in std::fs::read_dir(path)? {
                visit(&entry?.path(), usage, seen, deadline)?;
            }
        }
        Ok(())
    }

    let mut usage = DirectoryUsage::default();
    visit(
        path,
        &mut usage,
        &mut std::collections::HashSet::new(),
        deadline,
    )
    .ok()?;
    Some(usage)
}
