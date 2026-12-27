//! Retiring a checkout inline after its session closes.

use super::*;

impl Broker {
    /// Retire `session_id`'s checkout right after an automatic close, when
    /// the caller has time left (a budgeted maintenance pass). Anything the
    /// inline attempt keeps is retried by the lane, which a close requests
    /// anyway.
    pub(crate) fn retire_inline_after_close(
        &mut self,
        session_id: i64,
        deadline: Option<Instant>,
    ) -> bool {
        let Some(deadline) = deadline else {
            return false;
        };
        if deadline.saturating_duration_since(Instant::now()) < RETIRE_INLINE_MIN_BUDGET {
            return false;
        }
        let inline_deadline = deadline.min(Instant::now() + RETIRE_INLINE_BUDGET);
        let outcome = self
            .begin_checkout_retirement_run(inline_deadline)
            .and_then(|run| match run {
                Some(mut run) => {
                    run.inline = true;
                    self.retire_closed_checkout(session_id, &mut run).map(Some)
                }
                None => Ok(None),
            });
        match outcome {
            Ok(Some(outcome)) if outcome.retired() => {
                crate::phase_telemetry::add(
                    "checkout_retirement_inline_retired",
                    std::time::Duration::ZERO,
                );
                true
            }
            Ok(_) => false,
            Err(error) => {
                crate::warn_unrecorded::<(), _>("retire a checkout at close", Err(error));
                false
            }
        }
    }

    /// [`Self::retire_inline_after_close`] for a session that closed with no
    /// work (checkout phase 6): the checkout is retired at close under the
    /// phase-2 proofs, with no lane pass, and counted as
    /// `session_close_no_work_inline_retired`.
    pub(crate) fn retire_no_work_inline_after_close(
        &mut self,
        session_id: i64,
        deadline: Option<Instant>,
    ) -> bool {
        let retired = self.retire_inline_after_close(session_id, deadline);
        if retired {
            crate::session_churn::record(
                self.store_ref(),
                crate::session_churn::ChurnEvent::CloseNoWorkInlineRetired,
            );
        }
        retired
    }
}
