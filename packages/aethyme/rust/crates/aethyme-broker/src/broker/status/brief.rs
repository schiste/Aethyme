//! The brief status and its entry points.

use super::*;

impl Broker {
    // ── status (Phase 6) ──────────────────────────────────────────────

    /// `status` minus the implicit-lease refresh: the fast path behind
    /// `broker status --summary` (#182).
    ///
    /// Liveness is still derived and still persisted, so the event timeline
    /// keeps recording stale-session transitions and a cheap call does not
    /// create a blind spot. Only the per-session diff is skipped, because that
    /// is both the expensive part and the part a caller reading `summary` and
    /// `advice` does not consume. Overlap counts therefore come from the last
    /// refresh -- `leases_refreshed: false` says so in the output.
    ///
    /// Outstanding advisories are deliberately not marked as shown: this view
    /// does not render them, and recording a delivery that never happened
    /// would corrupt the shown-to-action correlation.
    pub fn status_brief(&mut self, now_ms: i64) -> Result<StatusBrief, BrokerOpError> {
        crate::status_reads::with_context(|| self.status_brief_with_read_context(now_ms))
    }

    fn status_brief_with_read_context(
        &mut self,
        now_ms: i64,
    ) -> Result<StatusBrief, BrokerOpError> {
        let total_started = std::time::Instant::now();
        let agents_started = std::time::Instant::now();
        let agents = self.agents(now_ms)?;
        let agents_ms = agents_started.elapsed().as_millis() as u64;
        let overlaps_started = std::time::Instant::now();
        let overlaps = self.lease_overlaps_after_agent_reconciliation(&agents)?;
        let overlaps_ms = overlaps_started.elapsed().as_millis() as u64;
        let mut brief = self.build_status_brief(agents, overlaps, now_ms)?;
        brief.phase_timings_ms.insert("agents".into(), agents_ms);
        brief
            .phase_timings_ms
            .insert("overlaps".into(), overlaps_ms);
        brief
            .phase_timings_ms
            .insert("total".into(), total_started.elapsed().as_millis() as u64);
        Ok(brief)
    }

    pub fn status_brief_snapshot(&self, now_ms: i64) -> Result<StatusBrief, BrokerOpError> {
        crate::status_reads::with_context(|| self.status_brief_snapshot_with_read_context(now_ms))
    }

    fn status_brief_snapshot_with_read_context(
        &self,
        now_ms: i64,
    ) -> Result<StatusBrief, BrokerOpError> {
        let total_started = std::time::Instant::now();
        let agents_started = std::time::Instant::now();
        let agents = self.agents_snapshot(now_ms)?;
        let agents_ms = agents_started.elapsed().as_millis() as u64;
        let overlaps_started = std::time::Instant::now();
        let overlaps = self.lease_overlaps_from_stored_status_views(&agents)?;
        let overlaps_ms = overlaps_started.elapsed().as_millis() as u64;
        let mut brief = self.build_status_brief(agents, overlaps, now_ms)?;
        brief.phase_timings_ms.insert("agents".into(), agents_ms);
        brief
            .phase_timings_ms
            .insert("overlaps".into(), overlaps_ms);
        brief
            .phase_timings_ms
            .insert("total".into(), total_started.elapsed().as_millis() as u64);
        Ok(brief)
    }
}
