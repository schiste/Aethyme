//! Deciding whether an environment is idle.

use super::{BusyState, Idleness, PROBE_TIMEOUT, busy_state, last_touch_ms, tighter, touch};
use std::time::Duration;

impl super::super::lifecycle::Lifecycle {
    /// Whether an environment is idle at `now`. Probes run only when every
    /// cheaper signal says idle, so their cost is bounded to environments
    /// about to be parked; a probe that says active counts as a touch.
    pub fn idleness(
        &self,
        record: &super::super::store::EnvironmentRecord,
        now: i64,
        probe: bool,
    ) -> Idleness {
        if let Some(until) = record.pinned_until
            && until > now
        {
            return Idleness::Pinned { until };
        }
        let cap = tighter(
            super::super::host_file_beside(&self.root).max_exec_busy_seconds,
            record.snapshot.max_exec_busy_seconds,
        )
        .map(Duration::from_secs);
        let busy = busy_state(&self.root, &record.env_id, now, cap);
        if busy == BusyState::Busy {
            return Idleness::Busy;
        }
        // A shared environment is in use while any environment that uses it
        // is active (#1217).
        if let super::super::compile::EnvironmentOwner::Ref { name } = &record.owner {
            let shared = name.split('@').next().unwrap_or_default();
            let consumed = self
                .store
                .list(Some(&record.repository))
                .is_ok_and(|records| {
                    records.iter().any(|other| {
                        other.phase == super::super::store::EnvironmentPhase::Active
                            && other.snapshot.uses_shared.iter().any(|used| used == shared)
                    })
                });
            if consumed {
                return Idleness::Busy;
            }
        }
        let last = record
            .last_activity_at
            .unwrap_or(record.updated_at)
            .max(last_touch_ms(&self.root, &record.env_id).unwrap_or(0));
        let idle_after = record.snapshot.idle_seconds as i64 * 1000;
        if now - last < idle_after {
            return Idleness::Recent {
                last_activity_at: last,
                idle_after: last + idle_after,
            };
        }
        if probe && self.probe_active(record) {
            crate::warn_unrecorded("record probed activity", touch(&self.root, &record.env_id));
            return Idleness::Probed;
        }
        Idleness::Idle {
            last_activity_at: last,
            idle_for_ms: now - last,
            busy_capped: busy == BusyState::Capped,
        }
    }

    /// Run each component's `activity_probe`. Exit 0 means active; a probe
    /// exiting 1 without stderr means idle. Other failures keep the environment awake.
    fn probe_active(&self, record: &super::super::store::EnvironmentRecord) -> bool {
        let Ok(bindings) = self.bindings_for(record) else {
            return true;
        };
        for component in &record.snapshot.components {
            let Some(text) = &component.commands.activity_probe else {
                continue;
            };
            let vars = super::super::exec::environment_variables(
                &record.snapshot,
                component,
                &bindings,
                1,
            );
            let mut command =
                super::super::exec::command(text, &bindings.worktree, &component.pass_env, &vars);
            match crate::bounded_output::output_limited_in_owned_group(
                &mut command,
                PROBE_TIMEOUT,
                64 * 1024,
            ) {
                Ok(crate::bounded_output::LimitedOutput::Completed(output))
                    if output.status.code() == Some(1) && output.stderr.is_empty() => {}
                Ok(crate::bounded_output::LimitedOutput::Completed(output))
                    if !output.status.success() =>
                {
                    eprintln!(
                        "warning: activity probe for {} failed ({})",
                        component.name, output.status
                    );
                    return true;
                }
                _ => return true,
            }
        }
        false
    }
}
