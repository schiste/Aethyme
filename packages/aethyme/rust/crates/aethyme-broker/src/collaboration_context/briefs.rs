//! Attaching and forgetting briefs.

use super::*;

/// A contribution is live while it has a contribution retention root that
/// is neither released nor past its boundary (the same rule reclamation
/// applies) and reclamation has not marked it. `?1` is the contribution,
/// `?2` the current time.
pub(super) const LIVE: &str = "(EXISTS (SELECT 1 FROM retention_roots r
     WHERE r.lineage_record_id = ?1 AND r.kind = 'contribution' AND r.released_ms IS NULL
       AND (r.until_ms IS NULL OR r.until_ms > ?2))
   AND NOT EXISTS (SELECT 1 FROM reclaimed_contributions g WHERE g.lineage_record_id = ?1))";

/// Attach `brief` to a retained contribution, replacing any earlier brief
/// (a revision of the same contribution's rationale). Returns the brief's
/// record ID. The brief is stored in the archive before the row naming it.
pub fn attach_brief(
    store: &mut CollaborationStore,
    contribution: &RecordId,
    brief: &Brief,
) -> Result<RecordId, ContextError> {
    let archive_use = archive_read(store)?;
    let _response = crate::collaboration_sensitive::response_use(store)
        .map_err(crate::collaboration_archive::ArchiveError::from)?;
    let errors = brief.validate();
    if !errors.is_empty() {
        return Err(ContextError::InvalidBrief(
            aethyme_contracts::experimental_v0::brief::BriefErrors(errors).to_string(),
        ));
    }
    if let Some(id) = revisions::attach_bound_brief(store, contribution, brief, &archive_use)? {
        return Ok(id);
    }
    let (bytes, id) = brief.to_record();
    let digest = put_object(store, &bytes)?;
    let now = crate::clock::epoch_ms();
    let transaction = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let retained: bool = transaction
        .query_row(
            "SELECT 1 FROM retained_contributions WHERE lineage_record_id = ?1",
            [contribution.as_str()],
            |_| Ok(true),
        )
        .optional()?
        .unwrap_or(false);
    if !retained {
        return Err(ContextError::NotRetained {
            id: contribution.as_str().to_string(),
        });
    }
    transaction.execute(
        "INSERT INTO contribution_briefs (lineage_record_id, brief_record_id, brief_sha256, attached_ms)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (lineage_record_id) DO UPDATE SET
             brief_record_id = excluded.brief_record_id,
             brief_sha256 = excluded.brief_sha256,
             attached_ms = excluded.attached_ms",
        (contribution.as_str(), id.as_str(), digest.hex(), now),
    )?;
    // Re-index on the next query: its scope-ref postings changed.
    forget(&transaction, contribution.as_str())?;
    transaction.commit()?;
    Ok(id)
}

/// Drop a contribution from the derived index, and every cached answer that
/// carries its data: a released or re-briefed contribution's content must not
/// outlive it in the cache, even though no key would reach those answers.
pub(crate) fn forget(
    connection: &rusqlite::Connection,
    contribution: &str,
) -> rusqlite::Result<()> {
    for sql in [
        "DELETE FROM context_postings WHERE lineage_record_id = ?1",
        "DELETE FROM context_indexed WHERE lineage_record_id = ?1",
        "DELETE FROM context_unreadable WHERE lineage_record_id = ?1",
        "DELETE FROM context_cache WHERE cache_key IN
             (SELECT cache_key FROM context_cache_members WHERE lineage_record_id = ?1)",
    ] {
        connection.execute(sql, [contribution])?;
    }
    Ok(())
}
