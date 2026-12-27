//! Fingerprint the rows garbage collection selects.

use super::*;

pub(super) fn append_gc_id_filter(
    sql: &mut String,
    column: &str,
    ids: Option<&[i64]>,
    next_parameter: &mut usize,
    values: &mut Vec<rusqlite::types::Value>,
) {
    let Some(ids) = ids else {
        return;
    };
    if ids.is_empty() {
        sql.push_str(" AND 0");
        return;
    }

    sql.push_str(" AND ");
    sql.push_str(column);
    sql.push_str(" IN (");
    for (index, id) in ids.iter().enumerate() {
        if index > 0 {
            sql.push_str(", ");
        }
        sql.push('?');
        sql.push_str(&next_parameter.to_string());
        *next_parameter += 1;
        values.push(rusqlite::types::Value::Integer(*id));
    }
    sql.push(')');
}

pub(super) fn gc_row_table(kind: crate::GcRowKind) -> (&'static str, &'static str) {
    match kind {
        crate::GcRowKind::Event => ("events", "event"),
        crate::GcRowKind::GateResult => ("gate_results", "gate_result"),
        crate::GcRowKind::Advisory => ("advisories", "advisory"),
        crate::GcRowKind::EntryExposure => ("entry_path_exposures", "entry_exposure"),
        crate::GcRowKind::IntegrationReconciliationEntry => (
            "integration_reconciliation_entries",
            "integration_reconciliation_entry",
        ),
        crate::GcRowKind::MergeQueue => ("merge_queue", "merge_queue"),
    }
}

fn update_gc_fingerprint_bytes(digest: &mut sha2::Sha256, bytes: &[u8]) {
    digest.update((bytes.len() as u64).to_be_bytes());
    digest.update(bytes);
}

pub(super) fn gc_row_content_fingerprint(
    kind: crate::GcRowKind,
    column_names: &[String],
    row: &rusqlite::Row<'_>,
) -> Result<String, rusqlite::Error> {
    use rusqlite::types::ValueRef;
    use sha2::Digest;

    let mut digest = sha2::Sha256::new();
    digest.update(b"aethyme-gc-row/v1\0");
    update_gc_fingerprint_bytes(&mut digest, gc_row_table(kind).1.as_bytes());
    digest.update((column_names.len() as u64).to_be_bytes());
    for (index, name) in column_names.iter().enumerate() {
        update_gc_fingerprint_bytes(&mut digest, name.as_bytes());
        match row.get_ref(index)? {
            ValueRef::Null => digest.update([0]),
            ValueRef::Integer(value) => {
                digest.update([1]);
                digest.update(value.to_be_bytes());
            }
            ValueRef::Real(value) => {
                digest.update([2]);
                digest.update(value.to_bits().to_be_bytes());
            }
            ValueRef::Text(value) => {
                digest.update([3]);
                update_gc_fingerprint_bytes(&mut digest, value);
            }
            ValueRef::Blob(value) => {
                digest.update([4]);
                update_gc_fingerprint_bytes(&mut digest, value);
            }
        }
    }
    Ok(format!("sha256:{:x}", digest.finalize()))
}
