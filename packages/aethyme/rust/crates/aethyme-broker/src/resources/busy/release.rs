//! Releasing a lease waits out a locked database instead of failing at once.

use super::*;

impl HostResourceCoordinator {
    /// Release `grant`, trying again while the database is locked until
    /// `wait` has passed. Returns the busy error if the lock outlasts it.
    pub(crate) fn release_waiting(
        &mut self,
        grant: &HostResourceGrant,
        wait: Duration,
    ) -> Result<HostResourceLease, HostResourceError> {
        let started = Instant::now();
        loop {
            let error = match self.release(
                &grant.lease.lease_id,
                grant.lease.generation,
                &grant.ownership_token,
            ) {
                Err(error) if error.is_busy() => error,
                other => return other,
            };
            let remaining = wait.saturating_sub(started.elapsed());
            if remaining.is_zero() {
                return Err(error);
            }
            let _span = crate::phase_telemetry::span("host_resource_release_retry");
            std::thread::sleep(OPEN_RETRY_PAUSE.min(remaining));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_release_waits_for_the_lock_and_gives_up_at_its_limit() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("h.db");
        let mut c = HostResourceCoordinator::open(&path).unwrap();
        let grant = c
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
        assert!(
            c.release_waiting(&grant, Duration::ZERO)
                .is_err_and(|error| error.is_busy())
        );
        let unlock = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            writer.execute_batch("ROLLBACK").unwrap();
        });
        let released = c.release_waiting(&grant, Duration::from_secs(30)).unwrap();
        unlock.join().unwrap();
        assert_eq!(released.state, HostLeaseState::Released);
    }
}
