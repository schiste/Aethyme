//! Phase advances and timings.

use super::{Lifecycle, LifecycleError};
use crate::environments::store::{EnvironmentPhase, EnvironmentRecord};
use crate::managed_services::ManagedServicePhase;
use serde_json::Value;
use std::time::Instant;

impl Lifecycle {
    pub(in crate::environments) fn advance(
        &mut self,
        record: &EnvironmentRecord,
        to: EnvironmentPhase,
        reason: &str,
        detail: Option<Value>,
    ) -> Result<EnvironmentRecord, LifecycleError> {
        Ok(self.store.transition(
            &record.env_id,
            record.phase_generation,
            to,
            reason,
            &self.actor,
            detail,
        )?)
    }

    pub(in crate::environments) fn component_to(
        &mut self,
        env_id: &str,
        component: &str,
        phases: &[ManagedServicePhase],
        identity: Option<&Value>,
        receipt: Option<&Value>,
    ) -> Result<(), LifecycleError> {
        let current = self
            .store
            .components(env_id)?
            .into_iter()
            .find(|c| c.component == component)
            .map(|c| c.phase);
        // Resume after the current phase when it is on the path, so a
        // replay never steps a component backwards.
        let start = current
            .and_then(|phase| phases.iter().position(|p| *p == phase))
            .map_or(0, |index| index + 1);
        for (index, phase) in phases.iter().enumerate().skip(start) {
            let last = index + 1 == phases.len();
            self.store.set_component(
                env_id,
                component,
                *phase,
                if last { identity } else { None },
                if last { receipt } else { None },
            )?;
        }
        Ok(())
    }

    /// Record how long a lifecycle step took (#1239). Never fails the step:
    /// an unrecorded timing is a gap in a trend, not a broken environment.
    pub(in crate::environments) fn record_timing(
        &mut self,
        repository: &str,
        metric: &str,
        env_id: &str,
        started: Instant,
        ok: bool,
    ) {
        if !self.store.records_timings() {
            return;
        }
        crate::warn_unrecorded(
            "record an environment timing",
            self.store.record_timing(
                repository,
                metric,
                env_id,
                started.elapsed().as_secs_f64(),
                ok,
            ),
        );
    }
}
