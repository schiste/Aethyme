//! Whether the installed build replaced the recorded one.

use super::*;

/// A build's identity for comparison. Full revisions include tracked dirty
/// state; historical events may only carry a legacy `describe` value.
fn identity(version: &str, revision: Option<&str>, commit: Option<&str>) -> String {
    if let Some(revision) = revision.filter(|revision| is_exact_revision(revision)) {
        return format!("{version} ({revision})");
    }
    match commit {
        Some(commit) => commit.to_string(),
        None => format!("{version} ({})", revision.unwrap_or("unknown revision")),
    }
}

fn is_exact_revision(revision: &str) -> bool {
    let oid = revision.strip_suffix("-dirty").unwrap_or(revision);
    matches!(oid.len(), 40 | 64) && oid.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// `Some((recorded, current))` when the installed build differs from the
/// session's record. Compare package version and exact full revisions when
/// both sides carry them so a tracked dirty build differs from a clean build
/// of the same commit. Otherwise compare commit OIDs when both are known; if
/// either is missing, compare package version and legacy `describe` labels so
/// adding commit metadata alone does not appear to replace the build.
pub fn replacement(recorded: &RecordedInstall, current: &BinaryBuild) -> Option<(String, String)> {
    let recorded_revision = recorded
        .revision
        .as_deref()
        .or(recorded.describe.as_deref());
    let current_revision = current.revision.as_deref().or(current.describe.as_deref());
    let both_have_exact_revisions = recorded_revision.is_some_and(is_exact_revision)
        && current_revision.is_some_and(is_exact_revision);
    let both_have_commits = recorded.commit.is_some() && current.commit.is_some();
    let before = identity(
        &recorded.version,
        recorded_revision,
        recorded.commit.as_deref(),
    );
    let after = identity(
        &current.version,
        current_revision,
        current.commit.as_deref(),
    );
    let changed = if both_have_exact_revisions {
        before != after
    } else if both_have_commits {
        recorded.commit.as_deref() != current.commit.as_deref()
    } else {
        (recorded.version.as_str(), recorded.describe.as_deref())
            != (current.version.as_str(), current.describe.as_deref())
    };
    changed.then_some((before, after))
}
