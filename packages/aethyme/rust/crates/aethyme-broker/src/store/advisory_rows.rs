//! Advisory projections.

use super::*;

pub(super) const ADVISORY_SELECT: &str = "SELECT id, identity, session_id, severity, queue_entry_id, \
     integration_sha, paths_json, evidence_json, created_at, resolution_state, acknowledged_at, \
     suppressed_at, resolved_at, resolution_evidence, audience, producer \
     FROM advisories";

pub(super) fn advisory_from_row(row: &rusqlite::Row<'_>) -> RowResult<Advisory> {
    let id = row.get(0)?;
    let severity: String = row.get(3)?;
    let paths_json: String = row.get(6)?;
    let evidence_json: String = row.get(7)?;
    let resolution_state: String = row.get(9)?;
    let suppressed_at: Option<i64> = row.get(11)?;
    let audience: String = row.get(14)?;
    let producer: String = row.get(15)?;
    Ok((|| {
        Ok(Advisory {
            id,
            identity: row.get(1)?,
            audience: crate::AdvisoryAudience::parse(&audience)?,
            producer: crate::AdvisoryProducer::parse(&producer)?,
            session_id: row.get(2)?,
            severity: AdvisorySeverity::parse(&severity)?,
            queue_entry_id: row.get(4)?,
            integration_sha: row.get(5)?,
            paths: serde_json::from_str(&paths_json).map_err(|source| {
                BrokerError::InvalidAdvisoryJson {
                    id,
                    field: "paths_json",
                    source,
                }
            })?,
            evidence: serde_json::from_str(&evidence_json).map_err(|source| {
                BrokerError::InvalidAdvisoryJson {
                    id,
                    field: "evidence_json",
                    source,
                }
            })?,
            created_at: row.get(8)?,
            resolution_state: if suppressed_at.is_some() {
                AdvisoryResolutionState::Suppressed
            } else {
                AdvisoryResolutionState::parse(&resolution_state)?
            },
            acknowledged_at: row.get(10)?,
            suppressed_at,
            resolved_at: row.get(12)?,
            resolution_evidence: row.get(13)?,
        })
    })())
}

pub(super) fn advisory_delivery_metric_from_row(
    row: &rusqlite::Row<'_>,
) -> RowResult<crate::AdvisoryDeliveryMetric> {
    let surface: String = row.get(2)?;
    let action: Option<String> = row.get(7)?;
    Ok((|| {
        Ok(crate::AdvisoryDeliveryMetric {
            advisory_id: row.get(0)?,
            session_id: row.get(1)?,
            surface: crate::AdvisoryDeliverySurface::parse(&surface)?,
            first_shown_at: row.get(3)?,
            last_shown_at: row.get(4)?,
            show_count: row.get::<_, i64>(5)?.max(0) as u64,
            acted_at: row.get(6)?,
            action: action
                .as_deref()
                .map(crate::AdvisoryAction::parse)
                .transpose()?,
        })
    })())
}
