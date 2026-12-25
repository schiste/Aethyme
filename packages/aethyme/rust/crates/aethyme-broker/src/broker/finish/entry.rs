//! The finish entry points.

use super::*;

impl Broker {
    /// Finish a session at the operator level: close it when there is no
    /// dirty work and no committed work waiting for submit/promotion;
    /// otherwise return actionable guidance without mutating state.
    pub fn finish(&mut self, session_id: i64) -> Result<FinishReport, BrokerOpError> {
        let _span = crate::phase_telemetry::span("finish_session");
        self.finish_with_options(session_id, FinishOptions::default())
    }

    pub fn finish_with_options(
        &mut self,
        session_id: i64,
        options: FinishOptions,
    ) -> Result<FinishReport, BrokerOpError> {
        self.finish_with_abandon(session_id, options, None)
    }

    /// [`Broker::finish_with_options`] that closes even when the session
    /// holds commits no remote has, recording that they were abandoned and
    /// why. Every other finish check still applies.
    pub fn finish_abandoning_unpushed(
        &mut self,
        session_id: i64,
        options: FinishOptions,
        reason: &str,
    ) -> Result<FinishReport, BrokerOpError> {
        self.finish_with_abandon(session_id, options, Some(reason))
    }

    pub(in super::super) fn finish_with_options_inner(
        &mut self,
        session_id: i64,
        options: FinishOptions,
        abandon_reason: Option<&str>,
    ) -> Result<FinishReport, BrokerOpError> {
        self.finish_with_options_inner_with_retention_audit(
            session_id,
            options,
            abandon_reason,
            |broker, at_ms| broker.cleanup_retention(at_ms),
        )
    }
}
