//! Read advisories and record that they were shown.

use super::*;

impl BrokerStore {
    /// Exact durable advisory lookup.
    pub fn advisory(&self, id: i64) -> Result<Option<Advisory>, BrokerError> {
        self.conn
            .query_row(
                &(ADVISORY_SELECT.to_owned() + " WHERE id = ?1"),
                [id],
                advisory_from_row,
            )
            .optional()?
            .transpose()
    }

    pub(in super::super) fn advisory_by_identity(
        &self,
        identity: &str,
    ) -> Result<Option<Advisory>, BrokerError> {
        self.conn
            .query_row(
                &(ADVISORY_SELECT.to_owned() + " WHERE identity = ?1"),
                [identity],
                advisory_from_row,
            )
            .optional()?
            .transpose()
    }

    /// Newest-first advisory inventory. The default operator view contains
    /// only outstanding rows; history remains available with `include_all`.
    pub fn advisories(&self, include_all: bool) -> Result<Vec<Advisory>, BrokerError> {
        let sql = if include_all {
            ADVISORY_SELECT.to_owned() + " ORDER BY id DESC"
        } else {
            ADVISORY_SELECT.to_owned() + " WHERE resolution_state = 'outstanding' ORDER BY id DESC"
        };
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map([], advisory_from_row)?;
        rows.map(|row| row?).collect()
    }

    /// Record content-free delivery correlation. Repeated displays update one
    /// row per advisory/surface, so ordinary command use cannot create an
    /// unbounded event stream. No task, arguments, paths, or evidence enter
    /// this table.
    pub fn record_advisories_shown(
        &mut self,
        advisories: &[Advisory],
        surface: crate::AdvisoryDeliverySurface,
    ) -> Result<(), BrokerError> {
        if advisories.is_empty() {
            return Ok(());
        }
        let now = now_ms();
        let tx = self.conn.transaction()?;
        for advisory in advisories {
            tx.execute(
                "INSERT INTO advisory_delivery_metrics (
                     advisory_id, session_id, surface, first_shown_at,
                     last_shown_at, show_count
                 ) VALUES (?1, ?2, ?3, ?4, ?4, 1)
                 ON CONFLICT(advisory_id, surface) DO UPDATE SET
                     last_shown_at = excluded.last_shown_at,
                     show_count = advisory_delivery_metrics.show_count + 1",
                params![advisory.id, advisory.session_id, surface.as_str(), now],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}
