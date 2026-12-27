//! Releasing a revision.

use super::*;

/// Explicitly end an inactive proposal's retention. Worker death and stop
/// never release source. The historical revision remains readable.
pub fn release_revision(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    id: &RecordId,
) -> Result<(), TargetError> {
    let _authority = authorize(store, owner)?;
    let revision = load_revision(store, id)?;
    if revision.target != owner.target {
        return Err(TargetError::Unauthorized);
    }
    let _archive = archive_use(store)?;
    let tx = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let active_wave: bool = tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM local_waves WHERE revision=?1 AND phase IN ('frozen','composing','verifying','outcome_unknown'))",
        [id.as_str()], |r| r.get(0),
    )?;
    let budget_held: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM local_budget_reservations WHERE revision=?1 AND phase IN ('reserved','partly_consumed','completion_pending','consumption_unknown'))", [revision.id.as_str()], |r|r.get(0))?;
    let capture_notice_pending: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM local_capture_notices n
         JOIN local_capture_notice_outcomes o USING(notice_id)
         WHERE n.revision=?1 AND o.status='pending')",
        [revision.id.as_str()],
        |row| row.get(0),
    )?;
    if active_wave || budget_held || capture_notice_pending {
        return Err(TargetError::Frozen);
    }
    let unresolved_transport: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM local_source_transports WHERE revision=?1 AND dispatched=1 AND (observation IN ('unobserved','unavailable') OR write_outcome IS NULL OR write_outcome NOT IN ('succeeded','failed','reconciled_succeeded','reconciled_failed')))",
        [id.as_str()], |r| r.get(0),
    )?;
    if unresolved_transport {
        return Err(TargetError::Frozen);
    }
    let active: Option<String> = tx.query_row(
        "SELECT active_revision FROM local_targets WHERE target = ?1",
        [&owner.target],
        |r| r.get(0),
    )?;
    if active.as_deref() == Some(id.as_str()) {
        return Err(TargetError::Frozen);
    }
    tx.execute(
        "DELETE FROM local_target_roots WHERE revision = ?1",
        [id.as_str()],
    )?;
    tx.execute(
        "UPDATE local_target_revisions SET released = 1 WHERE revision = ?1",
        [id.as_str()],
    )?;
    tx.commit()?;
    Ok(())
}
