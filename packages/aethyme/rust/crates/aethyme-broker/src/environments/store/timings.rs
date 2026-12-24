//! Timing measurements.

use super::{EnvironmentStore, StoreError, TIMINGS_KEPT, Timing, now_ms};
use rusqlite::{OptionalExtension, TransactionBehavior, params};

impl EnvironmentStore {
    /// Record how long a lifecycle step took (#1239), keeping the newest
    /// [`TIMINGS_KEPT`] per (repository, metric, outcome): failures are kept
    /// apart, so a crash loop never reads as fast.
    /// Whether lifecycle steps record their timings on this store.
    pub fn records_timings(&self) -> bool {
        self.record_timings
    }

    /// Override the `CI` / `AETHYME_ENV_TIMINGS` decision made at open.
    pub fn set_records_timings(&mut self, on: bool) {
        self.record_timings = on;
    }

    pub fn record_timing(
        &mut self,
        repository: &str,
        metric: &str,
        env_id: &str,
        seconds: f64,
        ok: bool,
    ) -> Result<(), StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO environment_timings (repository, metric, env_id, at, seconds, ok)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![repository, metric, env_id, now_ms(), seconds, ok],
        )?;
        tx.execute(
            "DELETE FROM environment_timings WHERE repository = ?1 AND metric = ?2 AND ok = ?3
             AND seq NOT IN (
               SELECT seq FROM environment_timings WHERE repository = ?1 AND metric = ?2 AND ok = ?3
               ORDER BY seq DESC LIMIT ?4)",
            params![repository, metric, ok, TIMINGS_KEPT as i64],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Every recorded timing of one repository, per metric, oldest first.
    pub fn timings(
        &self,
        repository: &str,
    ) -> Result<std::collections::BTreeMap<String, Vec<Timing>>, StoreError> {
        let exists = self
            .conn
            .query_row(
                "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'environment_timings'",
                [],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        if !exists {
            return Ok(Default::default());
        }
        let mut statement = self.conn.prepare(
            "SELECT metric, seconds, at, ok FROM environment_timings
             WHERE repository = ?1 ORDER BY seq",
        )?;
        let rows = statement.query_map(params![repository], |row| {
            Ok((
                row.get::<_, String>(0)?,
                Timing {
                    seconds: row.get(1)?,
                    at: row.get(2)?,
                    ok: row.get(3)?,
                },
            ))
        })?;
        let mut timings: std::collections::BTreeMap<String, Vec<Timing>> = Default::default();
        for row in rows {
            let (metric, timing) = row?;
            timings.entry(metric).or_default().push(timing);
        }
        Ok(timings)
    }
}
