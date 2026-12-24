//! A locked host database costs time, never a place in a queue or a lease.

use std::time::{Duration, Instant};

use super::*;

mod release;

/// Pause between tries to open a busy database.
const OPEN_RETRY_PAUSE: Duration = Duration::from_millis(500);

impl HostResourceError {
    /// SQLite refused because another connection held the lock.
    pub(crate) fn is_busy(&self) -> bool {
        matches!(self, Self::Sqlite(error) if matches!(
            error.sqlite_error_code(),
            Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
        ))
    }
}

impl HostResourceCoordinator {
    /// Open the database, trying again while it is locked until `wait` has
    /// passed. `between` runs before each further try, so a caller can renew
    /// what it already holds; its error ends the wait.
    pub(crate) fn open_waiting(
        path: &Path,
        wait: Duration,
        mut between: impl FnMut() -> Result<(), HostResourceError>,
    ) -> Result<Self, HostResourceError> {
        let started = Instant::now();
        loop {
            let error = match Self::open(path) {
                Err(error) if error.is_busy() => error,
                other => return other,
            };
            let remaining = wait.saturating_sub(started.elapsed());
            if remaining.is_zero() {
                return Err(error);
            }
            between()?;
            let _span = crate::phase_telemetry::span("host_resource_open_retry");
            std::thread::sleep(OPEN_RETRY_PAUSE.min(remaining));
        }
    }
    /// Renew `grant` and return whether it was renewed. `false` means only
    /// that the database was locked while the lease is still valid: nothing
    /// was lost and the next try renews it. Every other failure is an error.
    pub(crate) fn renew_unless_busy(
        &mut self,
        grant: &mut HostResourceGrant,
        ttl_seconds: u64,
    ) -> Result<bool, HostResourceError> {
        match self.renew(
            &grant.lease.lease_id,
            grant.lease.generation,
            &grant.ownership_token,
            ttl_seconds,
        ) {
            Ok(lease) => {
                grant.lease = lease;
                Ok(true)
            }
            Err(error) if error.is_busy() && now_ms() < grant.lease.expires_at => {
                crate::phase_telemetry::add("resource_lease_renewal_busy", Duration::ZERO);
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_renewal_lost_to_a_lock_is_an_error_only_after_the_lease_expired() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("h.db");
        let mut c = HostResourceCoordinator::open(&path).unwrap();
        let mut grant = c
            .acquire(&HostResourceRequest {
                schema_version: HOST_RESOURCE_REQUEST_SCHEMA_VERSION,
                request_id: "holder".into(),
                repository: "repo".into(),
                worktree_fingerprint: "w".into(),
                run_id: "run".into(),
                ttl_seconds: 60,
                holder_pid: Some(std::process::id()),
                resources: vec![HostResourceRequirement {
                    key: "key".into(),
                    resource: HostResourceKind::ExclusiveKey {
                        name: "shared".into(),
                    },
                }],
            })
            .unwrap();
        c.conn.busy_timeout(Duration::ZERO).unwrap();
        let writer = Connection::open(&path).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        assert!(!c.renew_unless_busy(&mut grant, 60).unwrap());
        let valid_until = std::mem::replace(&mut grant.lease.expires_at, 1);
        assert!(
            c.renew_unless_busy(&mut grant, 60)
                .is_err_and(|e| e.is_busy())
        );
        grant.lease.expires_at = valid_until;
        writer.execute_batch("ROLLBACK").unwrap();
        assert!(c.renew_unless_busy(&mut grant, 60).unwrap());
    }
}
