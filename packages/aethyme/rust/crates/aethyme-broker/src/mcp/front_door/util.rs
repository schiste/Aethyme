use super::*;

pub(super) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(super) fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

// ---------------------------------------------------------------------------
// The token

/// Whether `a` and `b` are equal, in time that does not depend on where
/// they differ or on their lengths (both are hashed first).
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let left = Sha256::digest(a);
    let right = Sha256::digest(b);
    left.iter()
        .zip(right.iter())
        .fold(0u8, |difference, (x, y)| difference | (x ^ y))
        == 0
}
