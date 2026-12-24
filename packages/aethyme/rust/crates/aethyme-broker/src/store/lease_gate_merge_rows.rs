//! Lease, gate result and merge queue projections.

use super::*;

pub(super) const LEASE_SELECT: &str =
    "SELECT id, session_id, path, kind, created_at, expires_at, released_at FROM leases";

pub(super) const GATE_RESULT_SELECT: &str = "SELECT id, gate_name, tree_hash, definition_hash, status, \
     failure_class, exit_code, duration_ms, log_path, session_id, created_at, wait_duration_ms, \
     first_output_ms, output_bytes, load_avg_1m_start, load_avg_1m_end, cpu_count, \
     free_disk_bytes_start, cleared_at, cleared_reason FROM gate_results";

pub(super) const MERGE_SELECT: &str = "SELECT id, session_id, head_commit, base_commit, status, \
     merged_tree, details_json, created_at, updated_at FROM merge_queue";

pub(super) fn lease_from_row(row: &rusqlite::Row<'_>) -> RowResult<Lease> {
    let kind: String = row.get(3)?;
    Ok((|| {
        Ok(Lease {
            id: row.get(0)?,
            session_id: row.get(1)?,
            path: row.get(2)?,
            kind: LeaseKind::parse(&kind)?,
            created_at: row.get(4)?,
            expires_at: row.get(5)?,
            released_at: row.get(6)?,
        })
    })())
}

pub(super) fn gate_result_from_row(row: &rusqlite::Row<'_>) -> RowResult<GateResult> {
    let status: String = row.get(4)?;
    let failure_class: Option<String> = row.get(5)?;
    Ok((|| {
        Ok(GateResult {
            id: row.get(0)?,
            gate_name: row.get(1)?,
            tree_hash: row.get(2)?,
            definition_hash: row.get(3)?,
            status: GateStatus::parse(&status)?,
            failure_class: failure_class
                .as_deref()
                .map(GateFailureClass::parse)
                .transpose()?,
            exit_code: row.get(6)?,
            duration_ms: row.get(7)?,
            log_path: row.get(8)?,
            session_id: row.get(9)?,
            created_at: row.get(10)?,
            wait_duration_ms: row.get(11)?,
            first_output_ms: row.get(12)?,
            output_bytes: row.get(13)?,
            cleared_at: row.get(18)?,
            cleared_reason: row.get(19)?,
            environment: GateEnvironment {
                load_avg_1m_start: row.get(14)?,
                load_avg_1m_end: row.get(15)?,
                cpu_count: row.get(16)?,
                free_disk_bytes_start: row.get(17)?,
                free_disk_bytes_end: None,
            },
        })
    })())
}

pub(super) fn merge_from_row(row: &rusqlite::Row<'_>) -> RowResult<MergeQueueEntry> {
    let status: String = row.get(4)?;
    Ok((|| {
        Ok(MergeQueueEntry {
            id: row.get(0)?,
            session_id: row.get(1)?,
            head_commit: row.get(2)?,
            base_commit: row.get(3)?,
            status: MergeStatus::parse(&status)?,
            merged_tree: row.get(5)?,
            details_json: row.get(6)?,
            created_at: row.get(7)?,
            updated_at: row.get(8)?,
        })
    })())
}
