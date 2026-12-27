//! The sealed envelope of one execution's resources.

use super::*;

pub(crate) fn build_envelope(execution: &ExecutionSnapshot) -> Result<Envelope, ResourceError> {
    let limits = execution.spec().profile.build_limits;
    Ok(Envelope {
        memory: limits
            .memory_bytes
            .checked_add(576 * MIB + 4 * limits.output_bytes)
            .ok_or(ResourceError::Stale)?,
        disk: 1024 * MIB + 4 * limits.output_bytes,
        pids: limits.pids.checked_add(32).ok_or(ResourceError::Stale)?,
        jobs: 2,
        time_ms: limits
            .timeout_ms
            .checked_add(600_000)
            .ok_or(ResourceError::Stale)?,
    })
}

pub(crate) fn verify_envelope(execution: &ExecutionSnapshot) -> Result<Envelope, ResourceError> {
    let limits = execution.spec().profile.verifier_limits;
    // The retained inventory is materialized only after admission. Reserve the
    // profile's maximum 32 sequential mandatory trials, not guessed task size.
    Ok(Envelope {
        memory: limits
            .memory_bytes
            .checked_add(576 * MIB + 4 * limits.output_bytes)
            .ok_or(ResourceError::Stale)?,
        disk: 1024 * MIB + 4 * limits.output_bytes,
        pids: limits.pids.checked_add(32).ok_or(ResourceError::Stale)?,
        jobs: 2,
        time_ms: limits
            .timeout_ms
            .checked_add(240_000)
            .and_then(|n| n.checked_mul(32))
            .and_then(|n| n.checked_add(600_000))
            .ok_or(ResourceError::Stale)?,
    })
}

impl Envelope {
    pub(crate) fn units(self) -> Result<Units, ResourceError> {
        Ok(Units {
            time_ms: i64::try_from(self.time_ms).map_err(|_| ResourceError::Stale)?,
            memory_bytes: i64::try_from(self.memory).map_err(|_| ResourceError::Stale)?,
            disk_bytes: i64::try_from(self.disk).map_err(|_| ResourceError::Stale)?,
            slots: i64::from(self.jobs),
            ..Units::default()
        })
    }
}
