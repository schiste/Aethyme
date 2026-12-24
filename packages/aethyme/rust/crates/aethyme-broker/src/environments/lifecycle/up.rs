//! Bringing an environment up.

use super::{Lifecycle, LifecycleError, Reconfigure, UpOptions, now_ms};
use crate::environments::compile::CompiledEnvironment;
use crate::environments::store::{EnvironmentPhase, EnvironmentRecord};
use std::path::Path;
use std::time::Instant;

impl Lifecycle {
    /// Bring an environment up from `snapshot`, or return it if already up.
    pub fn up(
        &mut self,
        snapshot: &CompiledEnvironment,
        worktree: &Path,
        main_root: Option<&Path>,
        session_id: Option<i64>,
        options: &UpOptions,
    ) -> Result<EnvironmentRecord, LifecycleError> {
        let _operation = self.operation_lock(&snapshot.env_id)?;
        self.require_up_approval(snapshot, worktree, main_root)?;
        // A warm up starts what exists; a cold one provisions (#1239). An
        // environment already up with this snapshot does nothing to time.
        let metric = match self.store.get(&snapshot.env_id)? {
            Some(r)
                if r.phase == EnvironmentPhase::Active && r.profile_digest == snapshot.digest =>
            {
                None
            }
            Some(r)
                if r.phase == EnvironmentPhase::Parked && r.profile_digest == snapshot.digest =>
            {
                Some(format!("up.{}", snapshot.profile))
            }
            _ => Some("up.cold".to_string()),
        };
        let started = Instant::now();
        let result = self.up_locked(snapshot, worktree, main_root, session_id, options);
        if let Some(metric) = metric {
            self.record_timing(
                &snapshot.repository,
                &metric,
                &snapshot.env_id,
                started,
                result.is_ok(),
            );
        }
        result
    }

    pub(super) fn up_locked(
        &mut self,
        snapshot: &CompiledEnvironment,
        worktree: &Path,
        main_root: Option<&Path>,
        session_id: Option<i64>,
        options: &UpOptions,
    ) -> Result<EnvironmentRecord, LifecycleError> {
        let mut record = self.store.register(snapshot, Some(worktree), session_id)?;
        if let Some(main_root) = main_root {
            self.store.set_main_root(&record.env_id, main_root)?;
        }
        if record.profile_digest != snapshot.digest {
            if let Some(updated) = self
                .store
                .replace_activity_probes(&record.env_id, snapshot)?
            {
                record = updated;
            } else {
                let plan = Reconfigure::new(&record.snapshot, snapshot);
                if !options.reconfigure && !plan.only_adds() {
                    return Err(LifecycleError::ReconfigureRequired {
                        env_id: record.env_id,
                    });
                }
                return self.reconfigure_locked(
                    record, snapshot, worktree, main_root, session_id, options, &plan,
                );
            }
        }
        if (
            record.snapshot.max_pin_seconds,
            record.snapshot.max_exec_busy_seconds,
        ) != (snapshot.max_pin_seconds, snapshot.max_exec_busy_seconds)
        {
            self.store.set_keep_awake_caps(
                &record.env_id,
                snapshot.max_pin_seconds,
                snapshot.max_exec_busy_seconds,
            )?;
        }
        if record.phase == EnvironmentPhase::Failed
            && (record.capacity_lease_id.is_some()
                || self
                    .store
                    .components(&record.env_id)?
                    .iter()
                    .any(|component| component.identity.is_some()))
        {
            return Err(LifecycleError::WrongPhase {
                env_id: record.env_id,
                phase: "failed",
                next: "run `aethyme env destroy <id> --retry` to settle the previous attempt before retrying up".into(),
            });
        }
        match record.phase {
            EnvironmentPhase::Active => {
                self.store.record_activity(&record.env_id, now_ms())?;
                return Ok(record);
            }
            EnvironmentPhase::Planned | EnvironmentPhase::Failed => {}
            // `up` is "make sure it is up": a parked environment is woken.
            EnvironmentPhase::Parked => return self.wake_locked(&record.env_id, options.wait),
            other => {
                return Err(LifecycleError::WrongPhase {
                    env_id: record.env_id,
                    phase: other.as_str(),
                    next: match other {
                        EnvironmentPhase::DestroyFailed => {
                            "run `aethyme env destroy <id> --retry`".into()
                        }
                        _ => "wait for the current operation, or check `aethyme env status <id>`"
                            .into(),
                    },
                });
            }
        }
        self.bring_up(record, worktree, options)
    }
}
