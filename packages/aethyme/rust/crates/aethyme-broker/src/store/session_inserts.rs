//! Insert a session with its context and planned leases.

use super::*;

// ── row mapping helpers ──────────────────────────────────────────────

pub(super) fn insert_session(
    tx: &Transaction<'_>,
    new: &NewSession,
    context: &SessionContext,
    now: i64,
) -> Result<i64, BrokerError> {
    let contract = new.repository_contract.as_ref();
    let inserted = tx.execute(
        "INSERT INTO sessions (worktree_path, branch, origin, status, task, diff_base,
                               adoption_base, adopted_head, repository_schema,
                               deployment_state_digest, aethyme_version,
                               gate_definition_digest, repository_contract_backfilled,
                               pid, command, log_path, agent_identity, repository_name,
                               tab_name, ai_provider, short_name, created_at,
                               updated_at, last_activity_at)
         VALUES (?1, ?2, ?3, 'active', ?4, ?5, COALESCE(?6, ?5),
                 COALESCE(?7, ?6, ?5), ?8, ?9, ?10, ?11, ?12, ?13,
                 ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?21, ?21)",
        params![
            new.worktree_path,
            new.branch,
            new.origin.as_str(),
            new.task,
            new.diff_base,
            new.adoption_base,
            new.adopted_head,
            contract.and_then(|value| value.repository_schema),
            contract.map(|value| &value.deployment_state_digest),
            contract.map(|value| &value.aethyme_version),
            contract.and_then(|value| value.gate_definition_digest.as_deref()),
            contract.is_some_and(|value| value.backfilled),
            new.pid,
            new.command,
            new.log_path,
            new.agent_identity,
            context.repository_name,
            context.tab_name,
            context.ai_provider,
            context.short_name,
            now,
        ],
    );
    match inserted {
        Ok(_) => {}
        Err(rusqlite::Error::SqliteFailure(err, _))
            if err.code == rusqlite::ErrorCode::ConstraintViolation =>
        {
            return Err(BrokerError::WorktreeAlreadyRegistered(
                new.worktree_path.clone(),
            ));
        }
        Err(err) => return Err(err.into()),
    }
    let id = tx.last_insert_rowid();
    insert_event(
        tx,
        now,
        crate::events::SESSION_REGISTERED,
        Some(id),
        Some(&crate::events::session_registered_payload(
            new.origin.as_str(),
            &new.branch,
            &new.worktree_path,
        )),
    )?;
    Ok(id)
}

pub(super) fn insert_session_context_event(
    tx: &Transaction<'_>,
    session_id: i64,
    context: &SessionContext,
    now: i64,
) -> Result<(), BrokerError> {
    if context.is_empty() {
        return Ok(());
    }
    insert_event(
        tx,
        now,
        crate::events::SESSION_CONTEXT_UPDATED,
        Some(session_id),
        Some(&crate::events::session_context_updated_payload(context)),
    )?;
    Ok(())
}

pub(super) fn insert_planned_explicit_leases(
    tx: &Transaction<'_>,
    session_id: i64,
    planned_paths: &[String],
    now: i64,
) -> Result<(), BrokerError> {
    for path in planned_paths {
        tx.execute(
            "INSERT INTO leases (session_id, path, kind, created_at, expires_at)
             VALUES (?1, ?2, 'explicit', ?3, NULL)
             ON CONFLICT (session_id, path, kind)
             DO UPDATE SET created_at = excluded.created_at,
                           expires_at = NULL,
                           released_at = NULL
             WHERE leases.released_at IS NOT NULL
                OR (leases.expires_at IS NOT NULL AND leases.expires_at <= ?3)",
            params![session_id, path, now],
        )?;
        insert_event(
            tx,
            now,
            crate::events::LEASE_CLAIMED,
            Some(session_id),
            Some(&crate::events::lease_path_payload(path)),
        )?;
    }
    Ok(())
}
