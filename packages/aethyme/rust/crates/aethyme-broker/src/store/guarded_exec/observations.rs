//! Observe the helper process of a guarded exec.

use super::*;

impl HelperObservationTarget {
    #[cfg(unix)]
    pub(crate) fn record(&self, outcome: &str, exit_code: Option<i32>) -> std::io::Result<()> {
        use std::os::unix::fs::MetadataExt as _;
        if !matches!(outcome, "succeeded" | "failed" | "cancelled")
            || (outcome == "succeeded" && exit_code != Some(0))
            || (outcome == "failed" && exit_code == Some(0))
            || !self.database.is_absolute()
            || self.receipt_id.len() != 32
            || !self.receipt_id.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(std::io::Error::other("invalid helper observation target"));
        }
        let check_identity = || -> std::io::Result<()> {
            let metadata = std::fs::symlink_metadata(&self.database)?;
            if !metadata.is_file() || metadata.dev() != self.device || metadata.ino() != self.inode
            {
                return Err(std::io::Error::other(
                    "helper observation database identity changed",
                ));
            }
            Ok(())
        };
        check_identity()?;
        // Fresh connection in the exec'd helper: never reuse a parent's SQLite
        // connection and never create or migrate a database from this path.
        let mut conn = rusqlite::Connection::open_with_flags(
            &self.database,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE
                | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX
                | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )
        .map_err(std::io::Error::other)?;
        conn.busy_timeout(std::time::Duration::from_millis(250))
            .map_err(std::io::Error::other)?;
        conn.pragma_update(None, "foreign_keys", true)
            .map_err(std::io::Error::other)?;
        check_identity()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(std::io::Error::other)?;
        let binding: Option<i64> = tx
            .query_row(
                "SELECT created_at_ms FROM guarded_exec_receipts
             WHERE receipt_id = ?1 AND session_id = ?2 AND phase != 'not_started'",
                params![self.receipt_id, self.session_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(std::io::Error::other)?;
        if binding != Some(self.created_at_ms) {
            return Err(std::io::Error::other(
                "helper observation receipt binding changed",
            ));
        }
        tx.execute(
            "INSERT OR IGNORE INTO guarded_exec_helper_observations
             (receipt_id, session_id, receipt_created_at_ms, direct_child_outcome, exit_code, observed_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![self.receipt_id, self.session_id, self.created_at_ms, outcome, exit_code,
                    super::super::now_ms().max(self.created_at_ms)],
        ).map_err(std::io::Error::other)?;
        // Bound diagnostics independently of unresolved parent receipts.
        tx.execute(
            "DELETE FROM guarded_exec_helper_observations WHERE session_id = ?1 AND receipt_id IN (
                 SELECT receipt_id FROM guarded_exec_helper_observations WHERE session_id = ?1
                 ORDER BY observed_at_ms DESC, receipt_id DESC LIMIT -1 OFFSET 100)",
            [self.session_id],
        )
        .map_err(std::io::Error::other)?;
        tx.commit().map_err(std::io::Error::other)
    }
}

impl super::super::BrokerStore {
    pub(crate) fn helper_observation_target(
        &self,
        session_id: i64,
        receipt_id: &str,
    ) -> Result<Option<HelperObservationTarget>, BrokerError> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            if self.path == std::path::Path::new(":memory:") {
                return Ok(None);
            }
            let database = self.path.canonicalize().map_err(|source| BrokerError::Io {
                path: self.path.clone(),
                source,
            })?;
            let metadata =
                std::fs::symlink_metadata(&database).map_err(|source| BrokerError::Io {
                    path: database.clone(),
                    source,
                })?;
            let created_at_ms = self.conn.query_row(
                "SELECT created_at_ms FROM guarded_exec_receipts WHERE receipt_id = ?1 AND session_id = ?2",
                params![receipt_id, session_id], |row| row.get(0),
            )?;
            Ok(Some(HelperObservationTarget {
                database,
                device: metadata.dev(),
                inode: metadata.ino(),
                session_id,
                receipt_id: receipt_id.into(),
                created_at_ms,
            }))
        }
        #[cfg(not(unix))]
        {
            let _unused = (session_id, receipt_id);
            Ok(None)
        }
    }

    pub(super) fn load_helper_observation(
        &self,
        receipt: &mut GuardedExecReceipt,
    ) -> Result<(), BrokerError> {
        receipt.helper_observation = self
            .conn
            .query_row(
                "SELECT direct_child_outcome, exit_code, observed_at_ms
             FROM guarded_exec_helper_observations
             WHERE receipt_id = ?1 AND session_id = ?2 AND receipt_created_at_ms = ?3",
                params![
                    receipt.receipt_id,
                    receipt.session_id,
                    receipt.created_at_ms
                ],
                |row| {
                    Ok(HelperObservation {
                        direct_child_outcome: row.get(0)?,
                        exit_code: row.get(1)?,
                        observed_at_ms: row.get(2)?,
                        process_group_cleanup: "unknown".into(),
                        ownership_audit: "not_run_by_helper".into(),
                    })
                },
            )
            .optional()?;
        Ok(())
    }
}
