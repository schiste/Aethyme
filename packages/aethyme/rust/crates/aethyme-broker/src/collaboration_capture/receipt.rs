//! Reading the receipt of a capture.

use super::*;

/// The receipt committed for `operation_id`, if any.
pub fn receipt(
    store: &mut CollaborationStore,
    operation_id: &OperationId,
) -> Result<Option<CaptureReceipt>, CaptureError> {
    let _response = crate::collaboration_sensitive::response_use(store)?;
    let row = store
        .connection()
        .query_row(
            "SELECT r.receipt_record_id, r.lineage_record_id, r.base_snapshot, r.result_snapshot,
                    r.durability, o.retention_until_ms
             FROM capture_receipts r JOIN capture_operations o USING (operation_id)
             WHERE r.operation_id = ?1",
            [operation_id.as_str()],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, Option<i64>>(5)?,
                ))
            },
        )
        .optional()?;
    let Some((receipt_id, lineage, base, result, durability, until)) = row else {
        return Ok(None);
    };
    let reclaimed: bool = store.connection().query_row(
        "SELECT EXISTS (SELECT 1 FROM reclaimed_contributions WHERE lineage_record_id = ?1)
             OR EXISTS (SELECT 1 FROM reclaimed_snapshots WHERE snapshot_id IN (?2, ?3))",
        rusqlite::params![lineage, base, result],
        |row| row.get(0),
    )?;
    let live_root: bool = store.connection().query_row(
        "SELECT EXISTS (SELECT 1 FROM retention_roots
             WHERE operation_id = ?1 AND kind = 'contribution' AND released_ms IS NULL
               AND (until_ms IS NULL OR until_ms > ?2))",
        rusqlite::params![operation_id.as_str(), now_ms()],
        |row| row.get(0),
    )?;
    let status = if reclaimed {
        "reclaimed"
    } else if live_root {
        "retained_local"
    } else {
        "released"
    };
    Ok(Some(CaptureReceipt {
        operation_id: operation_id.clone(),
        status,
        durability,
        contribution: record_id(&lineage, operation_id)?,
        base: snapshot_id(&base, operation_id)?,
        result: snapshot_id(&result, operation_id)?,
        retention: RetentionBoundary::from_until_ms(until),
        receipt_record_id: record_id(&receipt_id, operation_id)?,
    }))
}

pub(super) struct CaptureReleaseBinding {
    pub(super) op_lineage: Option<String>,
    pub(super) receipt_id: String,
    pub(super) digest_hex: String,
    pub(super) receipt_lineage: String,
    pub(super) receipt_base: String,
    pub(super) receipt_result: String,
    pub(super) durability: String,
    pub(super) until: Option<i64>,
}

pub(super) fn text(value: &str) -> Value {
    Value::String(value.to_string())
}

pub(super) fn object(members: Vec<(&str, Value)>) -> Value {
    Value::Object(
        Object::new(
            members
                .into_iter()
                .map(|(key, value)| (key.to_string(), value))
                .collect(),
        )
        .expect("distinct keys"),
    )
}
