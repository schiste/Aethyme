//! Resource samples.

use super::{EnvironmentRecord, EnvironmentStore, StoreError};
use rusqlite::{OptionalExtension, TransactionBehavior, params};

impl EnvironmentStore {
    /// Record one resource sample (#1218) and keep at most
    /// `keep` samples per (repository, profile).
    pub fn record_sample(
        &mut self,
        record: &EnvironmentRecord,
        sample: &super::super::metrics::Sample,
        keep: usize,
    ) -> Result<(), StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO environment_samples (env_id, repository, profile, at, bytes, cpu_pct, method)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                record.env_id,
                record.repository,
                record.profile,
                sample.sampled_at,
                sample.bytes.map(|b| b as i64),
                sample.cpu_pct,
                sample.method
            ],
        )?;
        tx.execute(
            "DELETE FROM environment_samples WHERE repository = ?1 AND profile = ?2 AND seq NOT IN (
               SELECT seq FROM environment_samples WHERE repository = ?1 AND profile = ?2
               ORDER BY seq DESC LIMIT ?3)",
            params![record.repository, record.profile, keep as i64],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// The newest sample of an environment.
    pub fn latest_sample(
        &self,
        env_id: &str,
    ) -> Result<Option<super::super::metrics::Sample>, StoreError> {
        if !self.has_samples_table()? {
            return Ok(None);
        }
        Ok(self
            .conn
            .query_row(
                "SELECT bytes, cpu_pct, method, at FROM environment_samples
                 WHERE env_id = ?1 ORDER BY seq DESC LIMIT 1",
                params![env_id],
                |row| {
                    Ok(super::super::metrics::Sample {
                        bytes: row.get::<_, Option<i64>>(0)?.map(|b| b as u64),
                        cpu_pct: row.get(1)?,
                        method: row.get(2)?,
                        sampled_at: row.get(3)?,
                    })
                },
            )
            .optional()?)
    }
}
