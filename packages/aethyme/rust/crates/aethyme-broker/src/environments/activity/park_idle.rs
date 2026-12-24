//! Parking idle environments and pinning them awake.

use super::{Idleness, MAX_PIN, now_ms, tighter};
use std::time::Duration;

impl super::super::lifecycle::Lifecycle {
    /// Park every active environment that is idle at `now`. Returns the ids
    /// it parked; a park that fails is recorded on its environment.
    pub fn park_idle(
        &mut self,
        now: i64,
    ) -> Result<Vec<String>, super::super::lifecycle::LifecycleError> {
        let mut parked = Vec::new();
        for record in self.store.list(None)? {
            if record.phase != super::super::store::EnvironmentPhase::Active {
                continue;
            }
            if let Idleness::Idle {
                idle_for_ms,
                busy_capped,
                ..
            } = self.idleness(&record, now, true)
            {
                if busy_capped {
                    crate::warn_unrecorded(
                        "record a capped exec",
                        self.store.note(
                            &record.env_id,
                            "exec busy cap reached",
                            "supervisor",
                            Some(&serde_json::json!({
                                "max_exec_busy_seconds": tighter(
                                    super::super::host_file_beside(&self.root).max_exec_busy_seconds,
                                    record.snapshot.max_exec_busy_seconds,
                                ),
                            })),
                        ),
                    );
                }
                match self.park(&record.env_id, "idle") {
                    Ok(_) => {
                        parked.push(record.env_id.clone());
                        crate::warn_unrecorded(
                            "record why an environment parked",
                            self.store.note(
                                &record.env_id,
                                "parked after idle",
                                "supervisor",
                                Some(&serde_json::json!({ "idle_for_ms": idle_for_ms })),
                            ),
                        );
                    }
                    Err(error) => crate::warn_unrecorded(
                        &format!("park idle environment {}", record.env_id),
                        Err::<(), _>(error),
                    ),
                }
            }
        }
        Ok(parked)
    }

    /// Keep an environment awake until `now + duration` (at most 24 h).
    pub fn pin(
        &mut self,
        env_id: &str,
        duration: Duration,
        reason: &str,
    ) -> Result<super::super::store::EnvironmentRecord, super::super::lifecycle::LifecycleError>
    {
        let record = self.store.resolve(env_id)?;
        let until = now_ms() + duration.min(MAX_PIN).as_millis() as i64;
        self.store
            .set_pin(&record.env_id, Some(until), Some(reason))?;
        self.store.note(
            &record.env_id,
            "pinned",
            &self.actor,
            Some(&serde_json::json!({ "until": until, "reason": reason })),
        )?;
        Ok(self.store.resolve(&record.env_id)?)
    }

    pub fn unpin(
        &mut self,
        env_id: &str,
    ) -> Result<super::super::store::EnvironmentRecord, super::super::lifecycle::LifecycleError>
    {
        let record = self.store.resolve(env_id)?;
        self.store.set_pin(&record.env_id, None, None)?;
        self.store
            .note(&record.env_id, "unpinned", &self.actor, None)?;
        Ok(self.store.resolve(&record.env_id)?)
    }
}
