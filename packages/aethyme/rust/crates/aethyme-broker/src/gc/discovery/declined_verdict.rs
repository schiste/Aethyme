//! Why an artifact was declined.

use super::*;

pub(in super::super) fn declined_artifacts(
    session_id: i64,
    worktree_path: &str,
    root: &Path,
    paths: Vec<PathBuf>,
    extras: &[String],
    deadline: Option<Instant>,
) -> (Vec<GcDeclinedArtifact>, bool) {
    let mut declined = Vec::new();
    for path in paths {
        if deadline_expired(deadline) {
            return (declined, false);
        }
        let Some(relative_dir) = repo_relative(root, &path) else {
            continue;
        };
        let usage = match deadline {
            Some(deadline) => crate::disk_headroom::directory_usage_bounded(&path, deadline),
            None => crate::disk_headroom::directory_usage_without_following_links(&path).ok(),
        };
        let Some(usage) = usage else {
            if deadline.is_some() {
                return (declined, false);
            }
            continue;
        };
        if usage.bytes > UNCLASSIFIED_ARTIFACT_REPORT_THRESHOLD_BYTES {
            declined.push(GcDeclinedArtifact {
                session_id,
                worktree_path: worktree_path.to_owned(),
                relative_dir,
                estimated_bytes: usage.bytes,
                estimated_inodes: Some(usage.inodes),
                reason: declined_reason(&path, extras).into(),
            });
        }
    }
    (declined, true)
}

/// Why an ignored directory was reported rather than proposed.
pub(in super::super) fn declined_reason(path: &Path, extras: &[String]) -> &'static str {
    let reviewed_only = path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| crate::artifact_catalog::is_reviewed_only(name, extras));
    if reviewed_only {
        "build output name with no witness GC can check; review it with `aethyme broker gc reclaim plan --session <id>`"
    } else {
        "git-ignored directory is outside the regenerable artifact catalog"
    }
}

pub(in super::super) fn recovery_archive_minimum_age_elapsed(
    archive: &crate::cleanup_resolve::OwnedRecoveryArchive,
    now: i64,
) -> bool {
    let minimum_age_ms = archive
        .minimum_archive_retention_ms
        .unwrap_or(crate::retention::MIN_RECOVERY_ARCHIVE_RETENTION_MS);
    now.checked_sub(archive.created_at_ms)
        .and_then(|age| u64::try_from(age).ok())
        .is_some_and(|age| age >= minimum_age_ms)
}
