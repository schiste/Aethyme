//! The worker's due checks, moved off ordinary commands.
//!
//! Every writable open used to run them: the cleanup outbox, the due-time
//! queries over the session history, the lane state and the launch checks. In
//! a busy repository that was about a second per command. An open now reads
//! one durable stamp. The open that finds it passed claims the next interval
//! by compare-and-set and starts `gc __check-due`, which runs the same
//! admission away from anything that waits. The stamp is a time, so a checker
//! or worker that dies holds nothing back past one interval.

use super::*;

/// Broker meta key: the earliest time (epoch ms) an open starts the next check.
const DUE_CHECK_KEY: &str = "gc.worker_due_check.next_ms";
/// How often ordinary commands start a check, at most.
const DUE_CHECK_INTERVAL_MS: i64 = 30_000;
/// The private action of the check process.
pub(crate) const DUE_CHECK_ACTION: &str = "__check-due";

/// New work was recorded: the next open starts a check without waiting.
pub(crate) fn request_due_check(store: &crate::BrokerStore) {
    crate::warn_unrecorded(
        "request the cleanup worker due check",
        store.meta_set(DUE_CHECK_KEY, "0"),
    );
}

/// Take the current interval: true for one caller once the stamp passed. A
/// stamp further away than one interval was written under another clock.
fn claim_due_check(store: &crate::BrokerStore, now: i64) -> bool {
    let Ok(current) = store.meta_get(DUE_CHECK_KEY) else {
        return false;
    };
    let next = current
        .as_deref()
        .and_then(|value| value.parse::<i64>().ok());
    if next.is_some_and(|next| next > now && next - now <= DUE_CHECK_INTERVAL_MS) {
        return false;
    }
    let claimed = now.saturating_add(DUE_CHECK_INTERVAL_MS).to_string();
    store
        .meta_compare_and_set(DUE_CHECK_KEY, current.as_deref(), &claimed)
        .unwrap_or(false)
}

impl Broker {
    /// What an ordinary open does about the detached worker.
    pub(crate) fn admit_worker_after_open(&mut self) -> Result<(), BrokerOpError> {
        if !claim_due_check(self.store_ref(), now_ms()) {
            crate::phase_telemetry::add("worker_admission_not_due", Duration::ZERO);
            return Ok(());
        }
        crate::phase_telemetry::add("worker_admission_check_claimed", Duration::ZERO);
        if !artifact_worker_process_is_suppressed()
            && (coordination::before_spawn(
                self.storage_context().host_state_dir.as_deref(),
                self.main_root(),
            ) || self.spawn_due_check())
        {
            return Ok(());
        }
        // No installed pair to start, or a process that starts none: run the
        // admission here, at most once per interval, so its deferrals and
        // recovery records are still written.
        self.maybe_start_artifact_sweep_worker(false)
    }

    /// Start `gc __check-due` for this repository. It is the running binary:
    /// picking a newer installed one stays with the admission it runs.
    fn spawn_due_check(&mut self) -> bool {
        let _span = crate::phase_telemetry::span("worker_admission_check_spawn");
        if crate::host_state::path_is_ephemeral(self.main_root()) {
            return false;
        }
        let Some((router, _engine)) = running_worker_binaries() else {
            return false;
        };
        let Ok(root) = std::fs::canonicalize(self.main_root()) else {
            return false;
        };
        let gate_scope = std::env::var_os(crate::gate_database::SCOPE_ENV);
        let args = ["broker", "gc", DUE_CHECK_ACTION];
        let Ok(mut command) =
            self.detached_worker_command(&router, &root, gate_scope.as_deref(), &args)
        else {
            return false;
        };
        // Not a deletion worker: it must be able to start one.
        command.env_remove(ARTIFACT_SWEEP_WORKER_ENV);
        configure_artifact_worker_process_group(&mut command);
        crate::bounded_output::spawn_serialized(&mut command).is_ok()
    }
}

mod process;
#[cfg(test)]
mod tests;

pub(crate) use process::run_due_check_process;
