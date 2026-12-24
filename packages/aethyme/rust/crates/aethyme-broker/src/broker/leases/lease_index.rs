//! Indexing lease paths and the paths a session changed.

use super::*;

pub(super) fn index_active_lease_paths_by_holder<'lease>(
    lease_paths: impl IntoIterator<Item = (i64, &'lease str)>,
) -> std::collections::HashMap<i64, Vec<&'lease str>> {
    let mut paths_by_holder: std::collections::HashMap<i64, Vec<&'lease str>> =
        std::collections::HashMap::new();
    for (holder_session_id, path) in lease_paths {
        paths_by_holder
            .entry(holder_session_id)
            .or_default()
            .push(path);
    }
    paths_by_holder
}

pub(super) fn holder_has_overlapping_active_lease(
    paths_by_holder: &std::collections::HashMap<i64, Vec<&str>>,
    holder_session_id: i64,
    path: &str,
) -> bool {
    paths_by_holder
        .get(&holder_session_id)
        .is_some_and(|paths| {
            paths
                .iter()
                .any(|lease_path| crate::leases::paths_overlap(path, lease_path))
        })
}

pub(super) fn implicit_lease_paths(
    session: &crate::types::Session,
    rules: &crate::leases::LeaseIgnoreRules,
    refs: &crate::merge::BaselineRefs,
    scan: ChangedFilesScan,
) -> Option<Vec<String>> {
    let _span = crate::phase_telemetry::span("implicit_lease_scan");
    let checkout = {
        let _span = crate::phase_telemetry::span("implicit_lease_discover");
        GitRepo::discover(Path::new(&session.worktree_path)).ok()?
    };
    // #41: derive the baseline instead of trusting the stored
    // adoption-time diff_base — after a conflict-rebase the stored
    // value inflates the diff with everyone else's promoted work.
    let base = {
        let _span = crate::phase_telemetry::span("implicit_lease_baseline");
        crate::merge::session_baseline(&checkout, refs)
            .or_else(|| session.diff_base.clone())
            .unwrap_or_else(|| "HEAD".to_string())
    };
    let _span = crate::phase_telemetry::span("implicit_lease_changed_files");
    let changed = match scan {
        ChangedFilesScan::Acting => crate::worktree_watch::changed_files(&checkout, &base),
        ChangedFilesScan::Peer => crate::worktree_watch::changed_files_for_peer(&checkout, &base),
    }
    .ok()?;
    Some(
        changed
            .into_iter()
            .filter(|path| !rules.is_ignored(path))
            .collect(),
    )
}
