//! Collecting artifact directories with their report.

use super::*;

/// Collect classified artifact directories and, when a checkout is supplied,
/// large ignored directories outside the catalog. The latter are opaque
/// evidence only; stopping at their boundary keeps the scan bounded and avoids
/// double-counting nested ignored trees.
pub(in super::super) fn collect_artifact_dirs_with_report(
    root: &Path,
    current: &Path,
    depth: usize,
    extras: &[String],
    checkout: Option<&GitRepo>,
    scan: &mut ArtifactScan,
) {
    if depth > ARTIFACT_SCAN_DEPTH {
        return;
    }
    let Ok(entries) = std::fs::read_dir(current) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !is_real_directory(&path) {
            continue;
        }
        // The worktree's own git metadata is never a build artifact.
        if path.file_name().is_some_and(|name| name == ".git") {
            continue;
        }
        if artifact_witness_for_with_extras(&path, extras).is_some() {
            scan.classified.push(path);
            continue;
        }
        let name = path.file_name().and_then(|name| name.to_str());
        if checkout.is_some()
            && name.is_some_and(|name| !is_known_artifact_name(name, extras))
            && repo_relative(root, &path).is_some_and(|relative| {
                checkout.is_some_and(|checkout| checkout.path_is_ignored(&relative))
            })
        {
            scan.declined.push(path);
            continue;
        }
        collect_artifact_dirs_with_report(root, &path, depth + 1, extras, checkout, scan);
    }
}

/// Collect build directories beneath `root`, never descending into one that
/// already matched and never following symlinks. This compatibility wrapper is
/// also used by the unit tests for the built-in catalog.
#[cfg(test)]
pub(in super::super) fn collect_artifact_dirs(
    root: &Path,
    current: &Path,
    depth: usize,
    found: &mut Vec<PathBuf>,
) {
    let mut scan = ArtifactScan::default();
    collect_artifact_dirs_with_report(root, current, depth, &[], None, &mut scan);
    found.extend(scan.classified);
}

pub(in super::super) fn collect_artifact_dirs_with_extras(
    root: &Path,
    current: &Path,
    depth: usize,
    extras: &[String],
    found: &mut Vec<PathBuf>,
) {
    let mut scan = ArtifactScan::default();
    collect_artifact_dirs_with_report(root, current, depth, extras, None, &mut scan);
    found.extend(scan.classified);
}

pub(in super::super) fn collect_artifact_scan(
    root: &Path,
    extras: &[String],
    checkout: &GitRepo,
) -> ArtifactScan {
    let mut scan = ArtifactScan::default();
    collect_artifact_dirs_with_report(root, root, 0, extras, Some(checkout), &mut scan);
    scan
}
