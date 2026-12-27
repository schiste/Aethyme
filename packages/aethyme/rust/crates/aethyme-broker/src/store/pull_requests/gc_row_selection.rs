//! Select the rows garbage collection may delete.

use super::*;

impl BrokerStore {
    pub(super) fn gc_row_candidates_on(
        conn: &rusqlite::Connection,
        event_cutoff: i64,
        gate_cutoff: i64,
        queue_cutoff: i64,
        only: Option<&[crate::GcRowCandidate]>,
        attach_fingerprints: bool,
    ) -> Result<Vec<crate::GcRowCandidate>, BrokerError> {
        use crate::{GcRowCandidate, GcRowKind};

        let event_ids = only.map(|rows| {
            rows.iter()
                .filter(|row| row.kind == GcRowKind::Event)
                .map(|row| row.id)
                .collect::<Vec<_>>()
        });
        let gate_ids = only.map(|rows| {
            rows.iter()
                .filter(|row| row.kind == GcRowKind::GateResult)
                .map(|row| row.id)
                .collect::<Vec<_>>()
        });
        let queue_ids = only.map(|rows| {
            rows.iter()
                .filter(|row| row.kind == GcRowKind::MergeQueue)
                .map(|row| row.id)
                .collect::<Vec<_>>()
        });
        let advisory_ids = only.map(|rows| {
            rows.iter()
                .filter(|row| row.kind == GcRowKind::Advisory)
                .map(|row| row.id)
                .collect::<Vec<_>>()
        });
        let exposure_ids = only.map(|rows| {
            rows.iter()
                .filter(|row| row.kind == GcRowKind::EntryExposure)
                .map(|row| row.id)
                .collect::<Vec<_>>()
        });
        let reconciliation_ids = only.map(|rows| {
            rows.iter()
                .filter(|row| row.kind == GcRowKind::IntegrationReconciliationEntry)
                .map(|row| row.id)
                .collect::<Vec<_>>()
        });

        let mut candidates = Vec::new();
        let blocker_needs = gc_event_blocker_needs_for_ids(conn, event_ids.as_deref())?;
        let unresolved_advisories = blocker_needs[0]
            && conn.query_row(
                "SELECT EXISTS(
                     SELECT 1 FROM advisories WHERE resolution_state != 'resolved'
                 )",
                [],
                |row| row.get::<_, bool>(0),
            )?;
        let outstanding_exposures = blocker_needs[1]
            && conn.query_row(
                "SELECT EXISTS(
                     SELECT 1 FROM entry_path_exposures WHERE state = 'outstanding'
                 )",
                [],
                |row| row.get::<_, bool>(0),
            )?;
        let unresolved_operations = blocker_needs[2]
            && conn.query_row(
                "SELECT EXISTS(
                     SELECT 1 FROM coordinated_operations
                     WHERE status IN ('prepared', 'running', 'outcome_unknown')
                 )",
                [],
                |row| row.get::<_, bool>(0),
            )?;
        let unresolved_queue = blocker_needs[3]
            && conn.query_row(
                "SELECT EXISTS(
                     SELECT 1 FROM merge_queue
                     WHERE status IN ('submitted', 'simulating', 'conflict', 'verified')
                 )",
                [],
                |row| row.get::<_, bool>(0),
            )?;

        let mut event_sql = String::from(GC_EVENT_CANDIDATES_SQL);
        let mut event_parameters = vec![
            rusqlite::types::Value::Integer(event_cutoff),
            rusqlite::types::Value::Integer(i64::from(u8::from(unresolved_advisories))),
            rusqlite::types::Value::Integer(i64::from(u8::from(outstanding_exposures))),
            rusqlite::types::Value::Integer(i64::from(u8::from(unresolved_operations))),
            rusqlite::types::Value::Integer(i64::from(u8::from(unresolved_queue))),
        ];
        let mut next_parameter = 6;
        append_gc_id_filter(
            &mut event_sql,
            "e.id",
            event_ids.as_deref(),
            &mut next_parameter,
            &mut event_parameters,
        );
        // Ordering by the age index avoids a full scan when few events have expired.
        // Restore the externally stable ID order after the bounded selection.
        event_sql.push_str(" ORDER BY e.ts, e.id");
        let mut events = conn.prepare(&event_sql)?;
        let rows =
            events.query_map(rusqlite::params_from_iter(event_parameters.iter()), |row| {
                Ok(GcRowCandidate {
                    kind: GcRowKind::Event,
                    id: row.get(0)?,
                    recorded_at: row.get(1)?,
                    estimated_bytes: row.get::<_, i64>(2)?.max(0) as u64,
                    gate_log_path: None,
                    content_fingerprint: None,
                })
            })?;
        let mut event_candidates = rows.collect::<Result<Vec<_>, _>>()?;
        event_candidates.sort_unstable_by_key(|candidate| candidate.id);
        candidates.extend(event_candidates);

        candidates.extend(Self::gc_gate_candidates_on(
            conn,
            gate_cutoff,
            gate_ids.as_deref(),
            GateSelection::REVIEWED,
        )?);

        let eligible_queue_ids = if only.is_some() {
            let mut query = String::from(
                "SELECT queue_entry_id FROM advisories WHERE 1 = 1
                 UNION
                 SELECT queue_entry_id FROM entry_path_exposures WHERE 1 = 1
                 UNION
                 SELECT queue_entry_id FROM integration_reconciliation_entries WHERE 1 = 1",
            );
            let mut values = Vec::new();
            let mut next_parameter = 1;
            let mut filter = String::new();
            append_gc_id_filter(
                &mut filter,
                "id",
                advisory_ids.as_deref(),
                &mut next_parameter,
                &mut values,
            );
            let anchor = "SELECT queue_entry_id FROM advisories WHERE 1 = 1";
            let position = query.find(anchor).expect("advisory parent lookup") + anchor.len();
            query.insert_str(position, &filter);

            filter.clear();
            append_gc_id_filter(
                &mut filter,
                "id",
                exposure_ids.as_deref(),
                &mut next_parameter,
                &mut values,
            );
            let anchor = "SELECT queue_entry_id FROM entry_path_exposures WHERE 1 = 1";
            let position = query.find(anchor).expect("exposure parent lookup") + anchor.len();
            query.insert_str(position, &filter);

            filter.clear();
            append_gc_id_filter(
                &mut filter,
                "id",
                reconciliation_ids.as_deref(),
                &mut next_parameter,
                &mut values,
            );
            let anchor =
                "SELECT queue_entry_id FROM integration_reconciliation_entries WHERE 1 = 1";
            let position = query.find(anchor).expect("reconciliation parent lookup") + anchor.len();
            query.insert_str(position, &filter);

            let mut statement = conn.prepare(&query)?;
            let ids = statement
                .query_map(rusqlite::params_from_iter(values.iter()), |row| {
                    row.get::<_, i64>(0)
                })?
                .collect::<Result<Vec<_>, _>>()?;
            let mut ids = ids;
            ids.extend(queue_ids.as_deref().unwrap_or_default().iter().copied());
            ids.sort_unstable();
            ids.dedup();
            Some(ids)
        } else {
            None
        };

        let mut queue_sql = String::from(
            "WITH eligible_queue AS (
            SELECT q.* FROM merge_queue q
            WHERE q.updated_at < ?1
              AND q.status IN ('promoted', 'externally_landed', 'rejected', 'superseded')
              AND NOT EXISTS (
                  SELECT 1 FROM sessions s
                  WHERE s.id = q.session_id AND s.cleanup_state = 'open'
              )
              AND NOT EXISTS (
                  SELECT 1 FROM sessions s
                  WHERE s.accepted_queue_entry_id = q.id
                    AND NOT EXISTS (
                        SELECT 1 FROM gc_checkpoint_pin_releases r
                        WHERE r.session_id = s.id
                          AND r.queue_entry_id = q.id
                    )
              )
              AND NOT EXISTS (
                  SELECT 1 FROM entry_path_exposures x
                  WHERE x.queue_entry_id = q.id AND x.state = 'outstanding'
              )
              AND NOT EXISTS (
                  SELECT 1 FROM advisories a
                  WHERE a.queue_entry_id = q.id AND a.resolution_state != 'resolved'
              )
              AND NOT EXISTS (
                  SELECT 1 FROM integration_reconciliation_intent_entries i
                  WHERE i.queue_entry_id = q.id
              )
            )
            SELECT 'merge_queue', q.id, q.updated_at,
                   length(q.head_commit) + length(q.base_commit)
                     + COALESCE(length(q.merged_tree), 0)
                     + COALESCE(length(q.details_json), 0) + 96
            FROM eligible_queue q
            WHERE 1 = 1
            UNION ALL
            SELECT 'advisory', a.id, q.updated_at,
                   length(a.identity) + length(a.paths_json) + length(a.evidence_json)
                     + COALESCE(length(a.resolution_evidence), 0) + 96
            FROM advisories a
            JOIN eligible_queue q ON q.id = a.queue_entry_id
            WHERE 1 = 1
            UNION ALL
            SELECT 'entry_exposure', x.id, q.updated_at,
                   length(x.promotion_sha) + length(x.paths_json)
                     + COALESCE(length(x.resolution_evidence), 0) + 96
            FROM entry_path_exposures x
            JOIN eligible_queue q ON q.id = x.queue_entry_id
            WHERE 1 = 1
            UNION ALL
            SELECT 'integration_reconciliation_entry', i.id, q.updated_at,
                   length(i.details_json) + length(i.old_merge_commit)
                     + COALESCE(length(i.upstream_landing), 0)
                     + COALESCE(length(i.replayed_commit), 0) + 64
            FROM integration_reconciliation_entries i
            JOIN eligible_queue q ON q.id = i.queue_entry_id
            WHERE 1 = 1",
        );
        let mut queue_parameters = vec![rusqlite::types::Value::Integer(queue_cutoff)];
        let mut next_parameter = 2;
        let mut filter = String::new();
        append_gc_id_filter(
            &mut filter,
            "q.id",
            eligible_queue_ids.as_deref(),
            &mut next_parameter,
            &mut queue_parameters,
        );
        let anchor = "WHERE q.updated_at < ?1";
        let position = queue_sql.find(anchor).expect("eligible queue id anchor") + anchor.len();
        queue_sql.insert_str(position, &filter);

        filter.clear();
        append_gc_id_filter(
            &mut filter,
            "q.id",
            queue_ids.as_deref(),
            &mut next_parameter,
            &mut queue_parameters,
        );
        let anchor = "FROM eligible_queue q\n            WHERE 1 = 1";
        let position = queue_sql.find(anchor).expect("queue parent filter anchor") + anchor.len();
        queue_sql.insert_str(position, &filter);

        filter.clear();
        append_gc_id_filter(
            &mut filter,
            "a.id",
            advisory_ids.as_deref(),
            &mut next_parameter,
            &mut queue_parameters,
        );
        let anchor = "FROM advisories a\n            JOIN eligible_queue q ON q.id = a.queue_entry_id\n            WHERE 1 = 1";
        let position = queue_sql.find(anchor).expect("advisory filter anchor") + anchor.len();
        queue_sql.insert_str(position, &filter);

        filter.clear();
        append_gc_id_filter(
            &mut filter,
            "x.id",
            exposure_ids.as_deref(),
            &mut next_parameter,
            &mut queue_parameters,
        );
        let anchor = "FROM entry_path_exposures x\n            JOIN eligible_queue q ON q.id = x.queue_entry_id\n            WHERE 1 = 1";
        let position = queue_sql.find(anchor).expect("exposure filter anchor") + anchor.len();
        queue_sql.insert_str(position, &filter);

        filter.clear();
        append_gc_id_filter(
            &mut filter,
            "i.id",
            reconciliation_ids.as_deref(),
            &mut next_parameter,
            &mut queue_parameters,
        );
        let anchor = "FROM integration_reconciliation_entries i\n            JOIN eligible_queue q ON q.id = i.queue_entry_id\n            WHERE 1 = 1";
        let position = queue_sql
            .find(anchor)
            .expect("reconciliation filter anchor")
            + anchor.len();
        queue_sql.insert_str(position, &filter);

        queue_sql.push_str(" ORDER BY 1, 2");
        let mut queue = conn.prepare(&queue_sql)?;
        let rows = queue.query_map(rusqlite::params_from_iter(queue_parameters.iter()), |row| {
            let kind = match row.get_ref(0)?.as_str()? {
                "merge_queue" => GcRowKind::MergeQueue,
                "advisory" => GcRowKind::Advisory,
                "entry_exposure" => GcRowKind::EntryExposure,
                "integration_reconciliation_entry" => GcRowKind::IntegrationReconciliationEntry,
                value => {
                    return Err(rusqlite::Error::FromSqlConversionFailure(
                        0,
                        rusqlite::types::Type::Text,
                        std::io::Error::other(format!("unknown GC row kind {value}")).into(),
                    ));
                }
            };
            Ok(GcRowCandidate {
                kind,
                id: row.get(1)?,
                recorded_at: row.get(2)?,
                estimated_bytes: row.get::<_, i64>(3)?.max(0) as u64,
                gate_log_path: None,
                content_fingerprint: None,
            })
        })?;
        candidates.extend(rows.collect::<Result<Vec<_>, _>>()?);
        if attach_fingerprints {
            attach_gc_row_content_fingerprints(conn, &mut candidates)?;
        }
        Ok(candidates)
    }
}
