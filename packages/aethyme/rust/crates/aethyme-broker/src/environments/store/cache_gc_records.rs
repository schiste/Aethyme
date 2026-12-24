//! The records cache garbage collection reads.

use super::{
    CACHE_GC_MAX_SNAPSHOT_BYTES, CACHE_GC_MAX_STORE_ROWS, CacheGcEnvironmentRecord,
    EnvironmentStore, StoreError, parse_phase, valid_env_id,
};
use rusqlite::params;
use std::time::Instant;

impl EnvironmentStore {
    pub(crate) fn cache_gc_records(
        &self,
        deadline: Option<Instant>,
    ) -> Result<Vec<CacheGcEnvironmentRecord>, StoreError> {
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            return Err(StoreError::CacheGcDeadline);
        }
        let mut statement = self.conn.prepare(
            "SELECT env_id, phase, spec_snapshot_json,
                    length(CAST(env_id AS BLOB)),
                    length(CAST(phase AS BLOB)),
                    length(CAST(spec_snapshot_json AS BLOB))
             FROM environments LIMIT ?1",
        )?;
        let mut rows = statement.query(params![(CACHE_GC_MAX_STORE_ROWS + 1) as i64])?;
        let mut records = Vec::new();
        let mut snapshot_bytes = 0_usize;
        while let Some(row) = rows.next()? {
            if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                return Err(StoreError::CacheGcDeadline);
            }
            if records.len() >= CACHE_GC_MAX_STORE_ROWS {
                return Err(StoreError::Corrupt(
                    "cache-use store row limit exceeded".into(),
                ));
            }
            // Check SQLite byte lengths before copying untrusted text into Rust
            // allocations. In particular, a corrupt row must not turn the
            // bounded reader into an unbounded String allocation.
            let env_id_bytes: i64 = row.get(3)?;
            let phase_bytes: i64 = row.get(4)?;
            let snapshot_len: i64 = row.get(5)?;
            if !(0..=16).contains(&env_id_bytes) || !(0..=64).contains(&phase_bytes) {
                return Err(StoreError::Corrupt(
                    "cache-use store identifier or phase exceeds its byte limit".into(),
                ));
            }
            let snapshot_len = usize::try_from(snapshot_len)
                .ok()
                .filter(|length| *length <= CACHE_GC_MAX_SNAPSHOT_BYTES)
                .ok_or_else(|| {
                    StoreError::Corrupt("cache-use snapshot byte limit exceeded".into())
                })?;
            snapshot_bytes = snapshot_bytes
                .checked_add(snapshot_len)
                .filter(|bytes| *bytes <= CACHE_GC_MAX_SNAPSHOT_BYTES)
                .ok_or_else(|| {
                    StoreError::Corrupt("cache-use snapshot byte limit exceeded".into())
                })?;
            let env_id: String = row.get(0)?;
            let phase: String = row.get(1)?;
            let snapshot_json: String = row.get(2)?;
            if !valid_env_id(&env_id) {
                return Err(StoreError::Corrupt(format!(
                    "environment id {env_id:?} is invalid"
                )));
            }
            let phase = parse_phase(&phase)?;
            let snapshot = serde_json::from_str(&snapshot_json)
                .map_err(|error| StoreError::Corrupt(format!("snapshot of {env_id}: {error}")))?;
            if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                return Err(StoreError::CacheGcDeadline);
            }
            records.push(CacheGcEnvironmentRecord {
                env_id,
                phase,
                snapshot,
            });
        }
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            return Err(StoreError::CacheGcDeadline);
        }
        Ok(records)
    }
}
