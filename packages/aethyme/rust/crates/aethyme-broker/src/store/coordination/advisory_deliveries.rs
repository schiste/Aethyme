//! Delivery metrics, outstanding advisories and acknowledgement.

use super::*;

impl BrokerStore {
    pub fn advisory_delivery_metrics(
        &self,
    ) -> Result<Vec<crate::AdvisoryDeliveryMetric>, BrokerError> {
        let mut stmt = self.conn.prepare(
            "SELECT advisory_id, session_id, surface, first_shown_at,
                    last_shown_at, show_count, acted_at, action
             FROM advisory_delivery_metrics
             ORDER BY advisory_id DESC, surface",
        )?;
        let rows = stmt.query_map([], advisory_delivery_metric_from_row)?;
        rows.map(|row| row?).collect()
    }

    pub fn advisory_delivery_summary(&self) -> Result<crate::AdvisoryDeliverySummary, BrokerError> {
        self.conn
            .query_row(
                "SELECT COUNT(DISTINCT advisory_id), COUNT(*),
                        COALESCE(SUM(show_count), 0),
                        COUNT(DISTINCT CASE WHEN acted_at IS NOT NULL THEN advisory_id END)
                 FROM advisory_delivery_metrics",
                [],
                |row| {
                    Ok(crate::AdvisoryDeliverySummary {
                        shown_advisories: row.get::<_, i64>(0)?.max(0) as usize,
                        surface_rows: row.get::<_, i64>(1)?.max(0) as usize,
                        total_shows: row.get::<_, i64>(2)?.max(0) as u64,
                        actioned_advisories: row.get::<_, i64>(3)?.max(0) as usize,
                    })
                },
            )
            .map_err(Into::into)
    }

    /// Outstanding advisories for one session, oldest first so repeated
    /// command-boundary notices stay deterministic and preserve chronology.
    pub fn outstanding_advisories_for_session(
        &self,
        session_id: i64,
    ) -> Result<Vec<Advisory>, BrokerError> {
        let mut stmt = self.conn.prepare(&format!(
            "{ADVISORY_SELECT}
             WHERE session_id = ?1 AND resolution_state = 'outstanding'
             ORDER BY id"
        ))?;
        let rows = stmt.query_map([session_id], advisory_from_row)?;
        rows.map(|row| row?).collect()
    }

    /// Idempotently acknowledge one advisory without deleting its evidence.
    pub fn acknowledge_advisory(&mut self, id: i64) -> Result<Advisory, BrokerError> {
        let existing = self
            .advisory(id)?
            .ok_or(BrokerError::AdvisoryNotFound(id))?;
        if existing.resolution_state == AdvisoryResolutionState::Acknowledged {
            return Ok(existing);
        }

        let now = now_ms();
        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE advisories
             SET resolution_state = 'acknowledged', acknowledged_at = ?2
             WHERE id = ?1 AND resolution_state = 'outstanding'",
            params![id, now],
        )?;
        tx.execute(
            "UPDATE advisory_delivery_metrics
             SET acted_at = COALESCE(acted_at, ?2), action = 'acknowledged'
             WHERE advisory_id = ?1",
            params![id, now],
        )?;
        tx.commit()?;
        self.advisory(id)?.ok_or(BrokerError::AdvisoryNotFound(id))
    }
}
