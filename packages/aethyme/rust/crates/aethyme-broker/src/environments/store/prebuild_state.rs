//! Prebuild state and footprints.

use super::{EnvironmentStore, StoreError, now_ms};
use rusqlite::{OptionalExtension, params};

impl EnvironmentStore {
    fn has_prebuild_table(&self) -> Result<bool, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'prebuild_state'",
                [],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    /// Every recorded prebuild (#1237): `(repository, name, main_root,
    /// state JSON)`. A store from before the table reads as empty.
    pub fn prebuild_states(&self) -> Result<Vec<(String, String, String, String)>, StoreError> {
        if !self.has_prebuild_table()? {
            return Ok(Vec::new());
        }
        let mut statement = self.conn.prepare(
            "SELECT repository, name, main_root, state FROM prebuild_state ORDER BY repository, name",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn set_prebuild_state(
        &mut self,
        repository: &str,
        name: &str,
        main_root: &str,
        state: &str,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO prebuild_state (repository, name, main_root, state, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(repository, name) DO UPDATE SET main_root = excluded.main_root,
               state = excluded.state, updated_at = excluded.updated_at",
            params![repository, name, main_root, state, now_ms()],
        )?;
        Ok(())
    }

    pub fn footprints(
        &self,
        repository: &str,
    ) -> Result<std::collections::BTreeMap<String, Vec<u64>>, StoreError> {
        if !self.has_samples_table()? {
            return Ok(Default::default());
        }
        let mut statement = self.conn.prepare(
            "SELECT profile, bytes FROM environment_samples
             WHERE repository = ?1 AND bytes IS NOT NULL ORDER BY seq",
        )?;
        let rows = statement.query_map(params![repository], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?;
        let mut history: std::collections::BTreeMap<String, Vec<u64>> = Default::default();
        for row in rows {
            let (profile, bytes) = row?;
            history.entry(profile).or_default().push(bytes as u64);
        }
        Ok(history)
    }
}
