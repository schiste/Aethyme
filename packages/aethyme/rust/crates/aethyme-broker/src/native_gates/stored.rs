//! Loading stored jobs.

use super::*;

pub(super) struct StoredJobRow {
    pub(in super::super) body: Vec<u8>,
    pub(in super::super) state: String,
    pub(in super::super) observation: Option<Vec<u8>>,
    pub(in super::super) target: String,
    pub(in super::super) revision: String,
    pub(in super::super) epoch: String,
    pub(in super::super) wave: String,
    pub(in super::super) roots_released_ms: Option<i64>,
}

/// Durable historical read. Dispatch separately requires current authority.
pub fn load(store: &CollaborationStore, key: &RecordId) -> Result<Job, NativeGateError> {
    let _response = crate::collaboration_sensitive::response_use(store)?;
    let row = store
        .read_connection()
        .query_row(
            "SELECT body,state,observation,target,revision,epoch,wave,roots_released_ms FROM local_native_gate_jobs WHERE id=?1",
            [key.as_str()],
            |row| {
                Ok(StoredJobRow {
                    body: row.get(0)?,
                    state: row.get(1)?,
                    observation: row.get(2)?,
                    target: row.get(3)?,
                    revision: row.get(4)?,
                    epoch: row.get(5)?,
                    wave: row.get(6)?,
                    roots_released_ms: row.get(7)?,
                })
            },
        )
        .optional()?
        .ok_or(NativeGateError::Mismatch)?;
    let rec = Record::decode(&row.body, &[&SCHEMA]).map_err(|_| NativeGateError::Mismatch)?;
    let body: Value = serde_json::from_slice(&row.body)?;
    let spec: Spec = serde_json::from_value(body["spec"].clone())?;
    if rec.id() != *key
        || rec.canonical_bytes() != row.body
        || spec.profile != PROFILE
        || spec.max_dispatches != 1
        || spec.execution_allowance_seconds != 300
        || spec.target != row.target
        || spec.revision != row.revision
        || spec.epoch != row.epoch
        || spec.wave != row.wave
    {
        return Err(NativeGateError::Mismatch);
    }
    Ok(Job {
        id: key.clone(),
        spec,
        state: row.state,
        observation: row
            .observation
            .map(|bytes| serde_json::from_slice(&bytes))
            .transpose()?,
        roots_released_ms: row.roots_released_ms,
    })
}

pub(super) fn load_exact_spec(
    store: &CollaborationStore,
    spec: &Spec,
) -> Result<Option<Job>, NativeGateError> {
    let key = record(spec)?.id();
    let exists: bool = store.read_connection().query_row(
        "SELECT EXISTS(SELECT 1 FROM local_native_gate_jobs WHERE id=?1)",
        [key.as_str()],
        |row| row.get(0),
    )?;
    if !exists {
        return Ok(None);
    }
    let job = load(store, &key)?;
    if job.spec != *spec {
        return Err(NativeGateError::Mismatch);
    }
    Ok(Some(job))
}
