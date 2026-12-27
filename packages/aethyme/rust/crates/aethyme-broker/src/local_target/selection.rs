//! Status, selection and dispositions.

use super::*;

pub fn status(store: &CollaborationStore, target: &str) -> Result<ControllerStatus, TargetError> {
    let (id, phase, resume, version): (Option<String>, String, Option<String>, i64) = store.read_connection().query_row(
        "SELECT active_revision, phase, resume_phase, version FROM local_targets WHERE target = ?1", [target],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    ).optional()?.ok_or(TargetError::Missing)?;
    Ok(ControllerStatus {
        revision: id.as_deref().map(record_id).transpose()?,
        phase: Phase::parse(&phase)?,
        resume_phase: resume.as_deref().map(Phase::parse).transpose()?,
        version,
    })
}

/// Explicit operator selection. A proposal never supersedes an active wave.
pub fn select_revision(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    id: &RecordId,
) -> Result<(), TargetError> {
    let _authority = authorize(store, owner)?;
    let revision = load_revision(store, id)?;
    if revision.target != owner.target || revision.issuer != owner.issuer {
        return Err(TargetError::Unauthorized);
    }
    let tx = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let active_wave: bool = tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM local_waves WHERE target=?1 AND phase IN ('frozen','composing','verifying','outcome_unknown'))",
        [&owner.target], |r| r.get(0),
    )?;
    let budget_held: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM local_budget_reservations WHERE target=?1 AND phase IN ('reserved','partly_consumed','completion_pending','consumption_unknown'))", [owner.target()], |r|r.get(0))?;
    if active_wave || budget_held {
        return Err(TargetError::Frozen);
    }
    let released: bool = tx.query_row(
        "SELECT released FROM local_target_revisions WHERE revision = ?1",
        [id.as_str()],
        |r| r.get(0),
    )?;
    if released {
        return Err(TargetError::Released);
    }
    let phase: String = tx.query_row(
        "SELECT phase FROM local_targets WHERE target = ?1",
        [&owner.target],
        |r| r.get(0),
    )?;
    if !matches!(
        Phase::parse(&phase)?,
        Phase::Disabled
            | Phase::Idle
            | Phase::Stopped
            | Phase::BlockedRequirement
            | Phase::BlockedTargetDrift
    ) {
        return Err(TargetError::Frozen);
    }
    tx.execute("UPDATE local_targets SET active_revision = ?2, phase = 'idle', resume_phase = NULL, version = version + 1 WHERE target = ?1", (&owner.target, id.as_str()))?;
    tx.commit()?;
    Ok(())
}

pub fn dispositions(
    store: &CollaborationStore,
    id: &RecordId,
) -> Result<Vec<ContributionDisposition>, TargetError> {
    let _response = crate::collaboration_sensitive::response_use(store)?;
    let history = load_revision_history_under_response(store, id, &_response)?;
    if history.id != *id || history.target.is_empty() || history.issuer.is_empty() {
        return Err(TargetError::Corrupt(
            "target revision history identity".into(),
        ));
    }
    let expected: BTreeSet<_> = history
        .spec
        .contributions
        .iter()
        .map(|contribution| contribution.id.as_str())
        .collect();
    let raw: Vec<(String, String, Option<String>)> = store.read_connection().prepare(
        "SELECT contribution, status, detail FROM local_target_dispositions WHERE revision = ?1 ORDER BY contribution",
    )?.query_map([id.as_str()], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<_, _>>()?;
    if raw.len() != expected.len()
        || raw
            .iter()
            .any(|(contribution, _, _)| !expected.contains(contribution.as_str()))
    {
        return Err(TargetError::Corrupt("target revision dispositions".into()));
    }
    raw.into_iter()
        .map(|(contribution, code, detail)| {
            Ok(ContributionDisposition {
                contribution,
                status: serde_json::from_value(serde_json::Value::String(code))?,
                detail,
            })
        })
        .collect()
}
