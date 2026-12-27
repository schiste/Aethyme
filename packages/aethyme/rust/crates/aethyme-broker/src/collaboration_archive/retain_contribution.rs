//! Retaining a contribution.

use super::*;

/// [`retain_contribution`] with the per-blob hook of [`retain_snapshot_with`],
/// run for both snapshots, so capture tests can interrupt a copy.
pub(crate) fn retain_contribution_with(
    store: &mut CollaborationStore,
    repo: &Path,
    base: &CommitOid,
    result: &CommitOid,
    before_blob: &mut dyn FnMut(usize) -> Result<(), ArchiveError>,
) -> Result<RetainedContribution, ArchiveError> {
    let mut before_copy_write = |_: &CommitOid, _: u64| {};
    let mut on_copy_error = |_: &ArchiveError| {};
    retain_contribution_inner(
        store,
        repo,
        base,
        result,
        before_blob,
        &mut before_copy_write,
        &mut on_copy_error,
    )
}

pub(super) fn retain_contribution_inner(
    store: &mut CollaborationStore,
    repo: &Path,
    base: &CommitOid,
    result: &CommitOid,
    before_blob: &mut dyn FnMut(usize) -> Result<(), ArchiveError>,
    before_copy_write: &mut dyn FnMut(&CommitOid, u64),
    on_copy_error: &mut dyn FnMut(&ArchiveError),
) -> Result<RetainedContribution, ArchiveError> {
    let unavailable = |detail: String| ArchiveError::HistoryUnavailable {
        base: base.as_str().to_string(),
        result: result.as_str().to_string(),
        detail,
    };
    refuse_partial_clone(repo)?;
    // In a shallow clone the boundary hides history, so a "not an ancestor"
    // answer there means "unknown", never "rewritten". Checked first.
    if git_text(repo, &["rev-parse", "--is-shallow-repository"])? == "true" {
        return Err(unavailable("the repository is a shallow clone".into()));
    }
    let ancestry = git_output(
        repo,
        &[
            "merge-base",
            "--is-ancestor",
            base.as_str(),
            result.as_str(),
        ],
    )?;
    match ancestry.status.code() {
        Some(0) => {}
        Some(1) => {
            return Err(ArchiveError::BaseNotAncestor {
                base: base.as_str().to_string(),
                result: result.as_str().to_string(),
            });
        }
        _ => {
            return Err(unavailable(
                String::from_utf8_lossy(&ancestry.stderr).trim().to_string(),
            ));
        }
    }
    let count = git_output(
        repo,
        &[
            "rev-list",
            "--count",
            "--first-parent",
            &format!("{}..{}", base.as_str(), result.as_str()),
        ],
    )?;
    if !count.status.success() {
        return Err(unavailable(
            String::from_utf8_lossy(&count.stderr).trim().to_string(),
        ));
    }
    let first_parent_commits: i64 = String::from_utf8_lossy(&count.stdout)
        .trim()
        .parse()
        .map_err(|_| unavailable("unreadable commit count".into()))?;

    // Both snapshots share the same Git object namespace and archive-use
    // guard. A reused object has already been verified and published.
    let mut published = PublishedBlobs::new();
    let base_snapshot = retain_snapshot_inner(
        store,
        repo,
        base,
        before_blob,
        before_copy_write,
        on_copy_error,
        &mut published,
    )?;
    let result_snapshot = retain_snapshot_inner(
        store,
        repo,
        result,
        before_blob,
        before_copy_write,
        on_copy_error,
        &mut published,
    )?;
    let format = ObjectReader::open(repo)?.format;
    let (bytes, lineage_record_id) = encode(
        object(vec![
            ("schema", text(CONTRIBUTION_LINEAGE_SCHEMA_NAME)),
            ("base", text(base_snapshot.snapshot_id.as_str())),
            ("result", text(result_snapshot.snapshot_id.as_str())),
            ("base_commit", text(base.as_str())),
            ("result_commit", text(result.as_str())),
            ("object_format", text(format.name())),
            ("first_parent_commits", Value::Integer(first_parent_commits)),
        ]),
        &CONTRIBUTION_LINEAGE_SCHEMA,
    );
    let digest = put_object(store, &bytes)?;
    store.connection().execute(
        "DELETE FROM reclaimed_contributions WHERE lineage_record_id = ?1",
        [lineage_record_id.as_str()],
    )?;
    store.connection().execute(
        "INSERT OR IGNORE INTO retained_contributions
             (lineage_record_id, record_sha256, base_snapshot, result_snapshot)
         VALUES (?1, ?2, ?3, ?4)",
        rusqlite::params![
            lineage_record_id.as_str(),
            digest.hex(),
            base_snapshot.snapshot_id.as_str(),
            result_snapshot.snapshot_id.as_str(),
        ],
    )?;
    Ok(RetainedContribution {
        base: base_snapshot,
        result: result_snapshot,
        lineage_record_id,
    })
}
