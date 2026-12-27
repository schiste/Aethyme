//! Whether proposed edits are covered by leases.

use super::*;

/// Determine whether each proposed edit path is covered by one of the
/// session's explicit leases. Implicit leases describe edits already made and
/// therefore cannot authorize future guarded writes.
pub fn plan_lease_coverage(
    session_id: i64,
    paths: &[String],
    leases: &[Lease],
    rules: &LeaseIgnoreRules,
) -> LeaseCoverageReport {
    let mut paths = paths.to_vec();
    paths.sort();
    paths.dedup();

    let entries = paths
        .into_iter()
        .map(|path| {
            let covered_by = leases
                .iter()
                .filter(|lease| {
                    lease.session_id == session_id
                        && lease.kind == LeaseKind::Explicit
                        && (path == lease.path
                            || (lease.path.ends_with('/') && path.starts_with(&lease.path)))
                })
                .max_by_key(|lease| lease.path.len())
                .map(|lease| lease.path.clone());
            if covered_by.is_some() || rules.is_ignored(&path) {
                LeaseCoverageEntry {
                    ignored: covered_by.is_none(),
                    path,
                    covered_by,
                    exact_claim: None,
                    recursive_claim: None,
                }
            } else {
                let recursive_claim = path
                    .trim_end_matches('/')
                    .rsplit_once('/')
                    .map(|(parent, _)| format!("{parent}/"));
                LeaseCoverageEntry {
                    exact_claim: Some(path.clone()),
                    path,
                    covered_by: None,
                    ignored: false,
                    recursive_claim,
                }
            }
        })
        .collect::<Vec<_>>();
    let missing_count = entries
        .iter()
        .filter(|entry| entry.covered_by.is_none() && !entry.ignored)
        .count();

    LeaseCoverageReport {
        session_id,
        paths: entries,
        missing_count,
    }
}

pub(crate) fn exact_directory_claim_warning(path: &str, is_directory: bool) -> Option<String> {
    (is_directory && !path.ends_with('/')).then(|| {
        format!(
            "{path} is an existing directory, but this lease is exact; append / to claim its subtree"
        )
    })
}
