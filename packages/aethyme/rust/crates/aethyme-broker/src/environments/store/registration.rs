//! Schema version, reopening and registration.

use super::{
    EnvironmentPhase, EnvironmentRecord, EnvironmentStore, STORE_SCHEMA_VERSION, StoreError,
    insert_transition, load_record, now_ms, owner_columns,
};
use crate::environments::compile::CompiledEnvironment;
use crate::managed_services::ManagedServicePhase;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use std::path::Path;

impl EnvironmentStore {
    pub(super) fn check_version(conn: &Connection) -> Result<(), StoreError> {
        let has_meta: bool = conn
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = 'meta'",
                [],
                |row| row.get::<_, i64>(0),
            )
            .map(|count| count > 0)?;
        if !has_meta {
            return Ok(());
        }
        let found: Option<String> = conn
            .query_row(
                "SELECT value FROM meta WHERE key = 'schema_version'",
                [],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(found) = found {
            let found: i64 = found
                .parse()
                .map_err(|_| StoreError::Corrupt(format!("schema_version {found:?}")))?;
            if found > STORE_SCHEMA_VERSION {
                return Err(StoreError::SchemaTooNew {
                    found,
                    supported: STORE_SCHEMA_VERSION,
                });
            }
        }
        Ok(())
    }

    /// Record an environment, or return the existing record for the same id.
    ///
    /// An existing live record is returned unchanged even if the snapshot
    /// differs: replacing the commands of something that may be running is a
    /// reconfiguration, which the lifecycle layer performs explicitly. A
    /// `destroyed` record is re-planned with the new snapshot.
    /// A second connection to the same database, for a reader that runs
    /// while this one is borrowed (a prebuild's stop check).
    pub fn reopen(&self) -> Result<Self, StoreError> {
        let path = self
            .conn
            .path()
            .filter(|path| !path.is_empty())
            .ok_or_else(|| StoreError::Corrupt("the environment store has no path".into()))?;
        Self::open(Path::new(path))
    }

    /// Refresh the repository keep-awake caps on a stored snapshot. They
    /// are outside the snapshot digest, so changing them is no reconfigure.
    pub fn set_keep_awake_caps(
        &mut self,
        env_id: &str,
        max_pin_seconds: Option<u64>,
        max_exec_busy_seconds: Option<u64>,
    ) -> Result<(), StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(mut record) = load_record(&tx, env_id)? else {
            return Ok(());
        };
        record.snapshot.max_pin_seconds = max_pin_seconds;
        record.snapshot.max_exec_busy_seconds = max_exec_busy_seconds;
        let json = serde_json::to_string(&record.snapshot)
            .map_err(|error| StoreError::Corrupt(error.to_string()))?;
        tx.execute(
            "UPDATE environments SET spec_snapshot_json = ?2 WHERE env_id = ?1",
            params![env_id, json],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn register(
        &mut self,
        snapshot: &CompiledEnvironment,
        worktree_root: Option<&Path>,
        session_id: Option<i64>,
    ) -> Result<EnvironmentRecord, StoreError> {
        let now = now_ms();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing = load_record(&tx, &snapshot.env_id)?;
        let snapshot_json = serde_json::to_string(snapshot)
            .map_err(|error| StoreError::Corrupt(error.to_string()))?;
        let root = worktree_root.map(|root| root.to_string_lossy().into_owned());
        match existing {
            Some(record) if record.phase != EnvironmentPhase::Destroyed => {
                tx.commit()?;
                return Ok(record);
            }
            Some(record) => {
                tx.execute(
                    "UPDATE environments SET profile_digest = ?2, spec_snapshot_json = ?3,
                       worktree_root = ?4, session_id = ?5, phase = 'planned',
                       phase_generation = phase_generation + 1, namespace = NULL,
                       reservation_lease_id = NULL, capacity_lease_id = NULL,
                       parked_at = NULL, last_error_json = NULL, updated_at = ?6
                     WHERE env_id = ?1",
                    params![
                        snapshot.env_id,
                        snapshot.digest,
                        snapshot_json,
                        root,
                        session_id,
                        now
                    ],
                )?;
                tx.execute(
                    "DELETE FROM environment_components WHERE env_id = ?1",
                    params![snapshot.env_id],
                )?;
                insert_transition(
                    &tx,
                    &snapshot.env_id,
                    Some(record.phase),
                    EnvironmentPhase::Planned,
                    "re-created",
                    "register",
                    now,
                    None,
                )?;
            }
            None => {
                let (owner_kind, owner_ref) = owner_columns(&snapshot.owner);
                tx.execute(
                    "INSERT INTO environments (env_id, repository, owner_kind, owner_ref,
                       worktree_fingerprint, worktree_root, session_id, profile, profile_digest,
                       spec_snapshot_json, phase, phase_generation, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'planned', 0, ?11, ?11)",
                    params![
                        snapshot.env_id,
                        snapshot.repository,
                        owner_kind,
                        owner_ref,
                        snapshot.worktree_fingerprint,
                        root,
                        session_id,
                        snapshot.profile,
                        snapshot.digest,
                        snapshot_json,
                        now
                    ],
                )?;
                insert_transition(
                    &tx,
                    &snapshot.env_id,
                    None,
                    EnvironmentPhase::Planned,
                    "registered",
                    "register",
                    now,
                    None,
                )?;
            }
        }
        for component in &snapshot.components {
            tx.execute(
                "INSERT INTO environment_components (env_id, component, runtime, phase, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(env_id, component) DO NOTHING",
                params![
                    snapshot.env_id,
                    component.name,
                    component.runtime.as_str(),
                    ManagedServicePhase::Intent.as_str(),
                    now
                ],
            )?;
        }
        let record = load_record(&tx, &snapshot.env_id)?
            .ok_or_else(|| StoreError::NotFound(snapshot.env_id.clone()))?;
        tx.commit()?;
        Ok(record)
    }
}
