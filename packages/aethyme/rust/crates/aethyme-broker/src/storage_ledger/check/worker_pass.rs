//! The pass as the worker runs it.

use super::*;

/// The detached worker: lower its priority, take the lock and run one pass
/// over this host.
pub fn run_worker_pass() -> Result<Ledger, String> {
    let host_state = crate::host_state::default_host_state_dir()
        .ok_or("the host state directory cannot be resolved")?;
    let host_cache = crate::host_state::default_host_cache_dir();
    lower_priority();
    let mut lock = WorkerLock::acquire(&host_state)?;
    let (budgets, budget_error) = Budgets::load(&host_state);
    let inputs = PassInputs {
        host_state: &host_state,
        roots: roots(&host_state, host_cache.as_deref()),
        budgets,
        free: &mut statvfs,
        measure_budget: MEASURE_BUDGET,
        pace: PACE,
        registry: host_state.join("host-resources.db"),
        budget_error,
    };
    let ledger = run_pass(inputs, Some(&mut lock)).map_err(|error| error.to_string())?;
    // Host temp folders are read, never evicted: a separate bounded reading
    // after the pass, at most every few minutes. Its failure fails nothing.
    crate::warn_unrecorded(
        "record the host temp folder reading",
        super::super::host_temp::refresh(
            &host_state,
            &super::super::host_temp::default_roots(),
            super::super::host_temp::MEASURE_BUDGET,
            false,
            &mut || {
                lock.beat();
                !lock.lost()
            },
        ),
    );
    Ok(ledger)
}
