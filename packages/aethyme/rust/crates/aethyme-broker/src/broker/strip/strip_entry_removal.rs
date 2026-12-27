//! Stripping at finish and under disk pressure.

use super::*;

impl Broker {
    /// Strip the closed session `session_id`'s checkout at `finish`, under
    /// the same rules as the lane (a fresh open-file observation; a process
    /// still in the checkout, such as the finishing shell, keeps it for the
    /// lane). Returns the directories moved into the trash.
    pub(crate) fn strip_checkout_at_finish(&self, session_id: i64) -> Result<usize, String> {
        // The finishing agent, so its own holder record does not keep the
        // checkout it is leaving (0.8.122 refused 3 of 3 at finish as
        // `holder_alive`: the holder was the agent running `finish`).
        let caller = match crate::session_holder::caller() {
            crate::session_holder::Caller::Agent(agent) => Some(agent),
            crate::session_holder::Caller::Unidentified => None,
        };
        self.strip_checkout_at_finish_as(session_id, caller.as_ref())
    }

    /// [`Self::strip_checkout_at_finish`] for the finishing `caller`.
    pub(crate) fn strip_checkout_at_finish_as(
        &self,
        session_id: i64,
        caller: Option<&crate::session_holder::AgentProcess>,
    ) -> Result<usize, String> {
        let _span = crate::phase_telemetry::span("checkout_strip_at_finish");
        let session = self
            .store_ref()
            .session(session_id)
            .map_err(|error| error.to_string())?;
        let deadline = Instant::now() + Duration::from_secs(15);
        let Some(mut run) = self
            .begin_checkout_retirement_run(deadline)
            .map_err(|error| error.to_string())?
        else {
            return Err("the open sessions' checkouts could not be resolved in time".into());
        };
        let mut report = CheckoutStripReport::default();
        let mut holders = crate::session_holder::RecordedHolderProcessTable::default();
        let venv_markers = crate::auto_cleanup::effective_venv_markers(self.main_root());
        match self.strip_one_checkout(
            &session,
            &mut run,
            &mut holders,
            deadline,
            StripContext {
                venv_markers: &venv_markers,
                finishing_caller: caller,
            },
            &mut report,
        ) {
            CheckoutStrip::Done(directories) => {
                if directories > 0 {
                    crate::phase_telemetry::add(
                        "checkout_strip_at_finish_stripped",
                        Duration::ZERO,
                    );
                }
                Ok(directories)
            }
            CheckoutStrip::Refused(code) => {
                crate::phase_telemetry::add(refused_counter(code), Duration::ZERO);
                Err(format!("kept for the retirement lane ({code})"))
            }
        }
    }

    /// Under storage pressure at `broker start`: strip closed checkouts
    /// (each checkout's renames under its own short lifecycle claim; the
    /// caller holds none) and then let the deleter run unpaced outside any
    /// claim, all within `budget`.
    pub(crate) fn strip_closed_checkouts_under_pressure(&self, budget: Duration) -> PressureRelief {
        let _span = crate::phase_telemetry::span("checkout_strip_under_pressure");
        let started = Instant::now();
        let deadline = started + budget;
        let strip_deadline = started + budget / 3;
        let report = {
            let _inventory = crate::git::WorktreeInventoryRunScope::enter();
            match self.begin_checkout_retirement_run(strip_deadline) {
                Ok(Some(mut run)) => {
                    self.strip_closed_checkouts(&mut run, strip_deadline, STRIP_CHECKOUTS_PER_RUN)
                }
                Ok(None) | Err(_) => CheckoutStripReport::default(),
            }
        };
        let strip_ms = elapsed_ms(started);
        let drain_started = Instant::now();
        let drained = self.drain_checkout_trash(deadline);
        PressureRelief {
            report,
            freed: drained.bytes,
            strip_ms,
            drain_ms: elapsed_ms(drain_started),
        }
    }
}
