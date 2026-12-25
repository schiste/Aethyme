//! Conflicts a jj catch-up introduced.

use super::*;

/// The change ids of conflicted commits between the default branch and `@`.
pub(super) fn jj_conflicted_changes(
    path: &Path,
    default: &crate::session_push::TrackedDefault,
) -> std::collections::BTreeSet<String> {
    let base = format!("{}@{}", default.branch, default.remote);
    let revset = format!("conflicts() & ({base}..@)");
    crate::vcs::run_jj(
        path,
        &[
            "log",
            "-r",
            &revset,
            "--no-graph",
            "-T",
            "change_id ++ \"\\n\"",
        ],
    )
    .map(|ids| {
        ids.lines()
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
            .collect()
    })
    .unwrap_or_default()
}

/// Paths conflicted in commits that this catch-up newly conflicted: those in
/// `base..@` that were not already conflicted before it (`pre`). `None` when
/// it conflicted nothing new.
pub(super) fn jj_new_conflicts(
    path: &Path,
    default: &crate::session_push::TrackedDefault,
    pre: &std::collections::BTreeSet<String>,
) -> Option<Vec<String>> {
    let now = jj_conflicted_changes(path, default);
    let fresh: Vec<&String> = now.iter().filter(|id| !pre.contains(*id)).collect();
    if fresh.is_empty() {
        return None;
    }
    let mut paths = Vec::new();
    for id in fresh {
        if let Ok(listed) = crate::vcs::run_jj_as_recorded(
            path,
            &[
                "log",
                "-r",
                id,
                "--no-graph",
                "-T",
                "json(self.conflicted_files().map(|file| file.path()))",
            ],
        ) && let Ok(files) = crate::vcs::parse_conflicted_file_paths_json(&listed)
        {
            paths.extend(files);
        }
    }
    paths.sort();
    paths.dedup();
    Some(paths)
}

/// Whether to look for conflicts in rewritten jj commits: after a clean sync,
/// and also after a failed one whose head had already moved.
pub(super) fn check_jj_conflicts(sync_ok: bool, head_moved: bool) -> bool {
    sync_ok || head_moved
}
