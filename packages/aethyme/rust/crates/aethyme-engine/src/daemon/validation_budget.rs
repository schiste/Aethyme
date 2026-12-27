//! The client side of the daemon socket.

use super::*;

impl RuntimeValidationBudget {
    pub fn new(max_elapsed: Duration, max_binary_bytes: u64) -> Self {
        let now = Instant::now();
        let bounded_elapsed = max_elapsed.min(MAX_RUNTIME_VALIDATION_TIME);
        Self {
            deadline: now.checked_add(bounded_elapsed).unwrap_or(now),
            remaining_binary_bytes: max_binary_bytes.min(MAX_RUNTIME_VALIDATION_BYTES),
        }
    }

    pub(super) fn remaining_time(&self) -> Result<Duration, String> {
        let remaining = self.deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            Err("managed runtime validation exceeded its time budget".into())
        } else {
            Ok(remaining)
        }
    }

    pub(super) fn charge_binary_bytes(&mut self, amount: u64) -> Result<(), String> {
        self.remaining_binary_bytes = self
            .remaining_binary_bytes
            .checked_sub(amount)
            .ok_or_else(|| "managed runtime validation exceeded its byte budget".to_string())?;
        Ok(())
    }

    pub(super) fn remaining_binary_bytes(&self) -> u64 {
        self.remaining_binary_bytes
    }
}
