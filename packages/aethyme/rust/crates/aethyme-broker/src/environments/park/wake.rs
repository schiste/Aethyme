//! Waking a parked environment.

use crate::environments::lifecycle::{Lifecycle, LifecycleError};
use crate::environments::store::{EnvironmentPhase, EnvironmentRecord};
use std::time::{Duration, Instant};

impl Lifecycle {
    /// Re-acquire capacity, start every component and wait for health.
    pub fn wake(
        &mut self,
        env_id: &str,
        wait: Duration,
    ) -> Result<EnvironmentRecord, LifecycleError> {
        let record = self.store.resolve(env_id)?;
        self.wake_shared_dependencies(&record, wait)?;
        let _operation = self.operation_lock(&record.env_id)?;
        let started = Instant::now();
        let result = self.wake_locked(&record.env_id, wait);
        // Waking is a warm up: everything provisioned is kept (#1239).
        // A refused wake started nothing, so it is not a warm up to time.
        if record.phase == EnvironmentPhase::Parked
            && !matches!(result, Err(LifecycleError::NotApproved(_)))
        {
            self.record_timing(
                &record.repository,
                &format!("up.{}", record.profile),
                &record.env_id,
                started,
                result.is_ok(),
            );
        }
        result
    }

    /// A consumer's shared environments may have parked while it was parked
    /// (#1274): bring each up (creating or waking it) before the consumer
    /// starts, so the URLs it was given answer.
    fn wake_shared_dependencies(
        &mut self,
        record: &EnvironmentRecord,
        wait: Duration,
    ) -> Result<(), LifecycleError> {
        if record.snapshot.uses_shared.is_empty() {
            return Ok(());
        }
        let main_root = record.main_root.clone().ok_or_else(|| {
            LifecycleError::Io(format!(
                "{}: shared environments need the repository's main checkout, which was not recorded",
                record.env_id
            ))
        })?;
        let host = super::super::load_host_file()
            .ok()
            .and_then(|(_, loaded)| loaded.value.ok())
            .unwrap_or_default();
        for name in &record.snapshot.uses_shared {
            self.shared_up(
                std::path::Path::new(&main_root),
                &record.repository,
                name,
                &host,
                wait,
            )?;
        }
        Ok(())
    }
}
