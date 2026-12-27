//! Writing transitions and loading records.

use super::{EnvironmentPhase, EnvironmentRecord, StoreError, parse_json, parse_phase};
use crate::environments::compile::{CompiledEnvironment, EnvironmentOwner};
use rusqlite::{Connection, OptionalExtension, params};

#[allow(clippy::too_many_arguments)]
pub(super) fn insert_transition(
    conn: &Connection,
    env_id: &str,
    from: Option<EnvironmentPhase>,
    to: EnvironmentPhase,
    reason: &str,
    actor: &str,
    at: i64,
    detail: Option<&serde_json::Value>,
) -> Result<(), StoreError> {
    conn.execute(
        "INSERT INTO environment_transitions (env_id, from_phase, to_phase, reason, actor, at, detail_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            env_id,
            from.map(EnvironmentPhase::as_str),
            to.as_str(),
            reason,
            actor,
            at,
            detail.map(serde_json::Value::to_string)
        ],
    )?;
    Ok(())
}

pub(super) fn load_record(
    conn: &Connection,
    env_id: &str,
) -> Result<Option<EnvironmentRecord>, StoreError> {
    let row = conn
        .query_row(
            "SELECT env_id, repository, owner_kind, owner_ref, worktree_fingerprint,
               worktree_root, session_id, profile, profile_digest, spec_snapshot_json,
               namespace, phase, phase_generation, reservation_lease_id, capacity_lease_id,
               created_at, updated_at, last_activity_at, pinned_until, pin_reason, parked_at,
               last_error_json, main_root
             FROM environments WHERE env_id = ?1",
            params![env_id],
            |row| {
                Ok((
                    (
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, Option<String>>(5)?,
                        row.get::<_, Option<i64>>(6)?,
                        row.get::<_, String>(7)?,
                        row.get::<_, String>(8)?,
                        row.get::<_, String>(9)?,
                        row.get::<_, Option<String>>(10)?,
                    ),
                    (
                        row.get::<_, String>(11)?,
                        row.get::<_, i64>(12)?,
                        row.get::<_, Option<String>>(13)?,
                        row.get::<_, Option<String>>(14)?,
                        row.get::<_, i64>(15)?,
                        row.get::<_, i64>(16)?,
                        row.get::<_, Option<i64>>(17)?,
                        row.get::<_, Option<i64>>(18)?,
                        row.get::<_, Option<String>>(19)?,
                        row.get::<_, Option<i64>>(20)?,
                        row.get::<_, Option<String>>(21)?,
                        row.get::<_, Option<String>>(22)?,
                    ),
                ))
            },
        )
        .optional()?;
    let Some((
        (
            env_id,
            repository,
            owner_kind,
            owner_ref,
            worktree_fingerprint,
            worktree_root,
            session_id,
            profile,
            profile_digest,
            snapshot_json,
            namespace,
        ),
        (
            phase,
            phase_generation,
            reservation_lease_id,
            capacity_lease_id,
            created_at,
            updated_at,
            last_activity_at,
            pinned_until,
            pin_reason,
            parked_at,
            last_error,
            main_root,
        ),
    )) = row
    else {
        return Ok(None);
    };
    let owner = match owner_kind.as_str() {
        "worktree" => EnvironmentOwner::Worktree {
            fingerprint: owner_ref,
        },
        "ref" => EnvironmentOwner::Ref { name: owner_ref },
        other => return Err(StoreError::Corrupt(format!("owner kind {other:?}"))),
    };
    let snapshot: CompiledEnvironment = serde_json::from_str(&snapshot_json)
        .map_err(|error| StoreError::Corrupt(format!("snapshot of {env_id}: {error}")))?;
    Ok(Some(EnvironmentRecord {
        env_id,
        repository,
        owner,
        worktree_fingerprint,
        worktree_root,
        main_root,
        session_id,
        profile,
        profile_digest,
        snapshot,
        namespace,
        phase: parse_phase(&phase)?,
        phase_generation,
        reservation_lease_id,
        capacity_lease_id,
        created_at,
        updated_at,
        last_activity_at,
        pinned_until,
        pin_reason,
        parked_at,
        last_error: parse_json(last_error)?,
    }))
}
