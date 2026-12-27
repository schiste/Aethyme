//! Recording the parts of an operation already timed by its caller.

use super::ACTIVE;

/// Keep a breakdown of time already measured without adding another interval.
pub(crate) fn add_breakdown(name: &'static str, micros: u64) {
    ACTIVE.with(|active| {
        if let Some(recorder) = active.borrow().as_ref()
            && let Ok(mut accumulated) = recorder.0.lock()
        {
            accumulated.add_total(name, micros);
        }
    });
}
