//! Open the job store.

use super::*;

impl JobStore {
    pub fn open(path: &Path) -> Result<Self, JobError> {
        Self::open_with_flags(path, OpenFlags::default())
    }

    /// The service supplies a validated canonical private directory. Keep
    /// its stricter no-follow policy out of the existing general store API.
    #[cfg(unix)]
    pub(crate) fn open_private(path: &Path) -> Result<Self, JobError> {
        Self::open_with_flags(path, OpenFlags::default() | OpenFlags::SQLITE_OPEN_NOFOLLOW)
    }

    fn open_with_flags(path: &Path, flags: OpenFlags) -> Result<Self, JobError> {
        let mut conn = Connection::open_with_flags(path, flags)?;
        conn.busy_timeout(Duration::from_secs(2))?;
        // Do not change journal mode or schema before checking identity. In
        // particular, accidentally selecting broker.db must leave it intact.
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let application: i64 = tx.query_row("PRAGMA application_id", [], |r| r.get(0))?;
        let version: i64 = tx.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if application == 0 && version == 0 {
            let objects: i64 = tx.query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE name NOT GLOB 'sqlite_*'",
                [],
                |r| r.get(0),
            )?;
            if objects != 0 {
                return Err(JobError::IncompatibleDatabase);
            }
            tx.execute_batch(SCHEMA)?;
            tx.pragma_update(None, "application_id", APPLICATION_ID)?;
            tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        } else if application != APPLICATION_ID || version != SCHEMA_VERSION {
            return Err(JobError::IncompatibleDatabase);
        }
        tx.commit()?;
        conn.pragma_update(None, "foreign_keys", true)?;
        // FULL makes a committed response durable across service restart; WAL
        // keeps status reads independent of writers on other connections.
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "FULL")?;
        Ok(Self { conn })
    }

    #[cfg(unix)]
    pub(crate) fn new_worker_generation(&self) -> Result<String, JobError> {
        Ok(self
            .conn
            .query_row("SELECT lower(hex(randomblob(16)))", [], |r| r.get(0))?)
    }
}
