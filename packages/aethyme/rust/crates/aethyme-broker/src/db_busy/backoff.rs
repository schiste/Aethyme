//! The retry budget, backoff and busy handler wait.

use super::*;

fn budget() -> Duration {
    #[cfg(test)]
    if let Some(budget) = TEST_BUDGET.with(Cell::get) {
        return budget;
    }
    BUSY_WAIT_BUDGET
}

/// A pseudo-random factor in [0.5, 1.5), so waiters that collided once do
/// not retry in lockstep.
fn jitter(delay: Duration) -> Duration {
    let next = JITTER_STATE.with(|state| {
        let mut x = state.get();
        if x == 0 {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.subsec_nanos() as u64)
                .unwrap_or(0);
            x = nanos ^ (u64::from(std::process::id()) << 32) ^ 0x9E37_79B9_7F4A_7C15;
        }
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        state.set(x);
        x
    });
    let factor_permille = 500 + next % 1000;
    delay * u32::try_from(factor_permille).unwrap_or(1000) / 1000
}

pub(super) fn backoff(count: i32) -> Duration {
    let shift = u32::try_from(count.clamp(0, 16)).unwrap_or(0);
    let base = FIRST_BACKOFF
        .checked_mul(1u32 << shift)
        .unwrap_or(MAX_BACKOFF)
        .min(MAX_BACKOFF);
    jitter(base).max(Duration::from_millis(1))
}

/// SQLite calls this while another connection holds a lock this statement
/// needs; `count` is how often it already did for the same locking event.
/// Returning `true` retries, `false` fails the statement with SQLITE_BUSY.
/// `holder_path` is the record of this connection's own database.
pub(super) fn busy_wait(count: i32, holder_path: Option<&Path>) -> bool {
    let now = Instant::now();
    let holder_of_this_database = || holder_path.and_then(read_live_holder);
    let started = WAIT_STARTED.with(|slot| match slot.get() {
        Some(started) if count > 0 => started,
        _ => {
            slot.set(Some(now));
            now
        }
    });
    if count == 0 {
        // A new wait: an earlier failure no error claimed is stale now.
        LAST_FAILURE.with(|slot| slot.borrow_mut().take());
        let holder = holder_of_this_database().map(|holder| holder.command);
        WAIT_HOLDER.with(|slot| *slot.borrow_mut() = holder);
    }
    let waited = now.saturating_duration_since(started);
    let budget = budget();
    if waited >= budget {
        WAIT_STARTED.with(|slot| slot.set(None));
        let holder = holder_of_this_database();
        crate::phase_telemetry::add("broker_db_busy_failure", Duration::ZERO);
        LAST_FAILURE.with(|slot| {
            *slot.borrow_mut() = Some(BusyFailure {
                waited,
                holder,
                at: Instant::now(),
            });
        });
        return false;
    }
    let delay = backoff(count).min(budget.saturating_sub(waited));
    std::thread::sleep(delay);
    crate::phase_telemetry::add("broker_db_busy_wait", delay);
    crate::phase_telemetry::add("broker_db_busy_retry", Duration::ZERO);
    let holder = WAIT_HOLDER.with(|slot| slot.borrow().clone());
    crate::phase_telemetry::add_keyed(
        "broker_db_busy_wait_by_holder",
        holder.as_deref().unwrap_or("unrecorded"),
        delay,
    );
    true
}
