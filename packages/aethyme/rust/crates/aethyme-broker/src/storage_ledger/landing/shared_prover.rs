//! The process-wide prover.

use super::*;

/// The prover every archive check in this process shares.
pub fn shared() -> std::sync::MutexGuard<'static, LandingProver> {
    static SHARED: OnceLock<Mutex<LandingProver>> = OnceLock::new();
    SHARED
        .get_or_init(|| Mutex::new(LandingProver::default()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}
