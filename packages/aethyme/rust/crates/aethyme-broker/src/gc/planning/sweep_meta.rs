//! Reading the sweep's meta values within their namespace.

use super::*;

pub(in super::super) fn scoped_artifact_sweep_key(namespace: &str, legacy_key: &str) -> String {
    let suffix = legacy_key
        .strip_prefix(ARTIFACT_SWEEP_META_PREFIX)
        .unwrap_or(legacy_key);
    format!("gc.artifact_sweep.v2.{namespace}.{suffix}")
}

pub(in super::super) fn bounded_text_meta_get(
    store: &crate::BrokerStore,
    key: &str,
    max_bytes: usize,
    field_label: &str,
) -> Result<Option<String>, BrokerOpError> {
    let value = store
        .connection()
        .query_row(
            "SELECT typeof(value), length(CAST(value AS BLOB)),
                    CASE WHEN typeof(value) = 'text'
                              AND length(CAST(value AS BLOB)) <= ?2
                         THEN CAST(value AS BLOB)
                         ELSE NULL
                    END
             FROM meta WHERE key = ?1",
            rusqlite::params![key, max_bytes as i64],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<i64>>(1)?,
                    row.get::<_, Option<Vec<u8>>>(2)?,
                ))
            },
        )
        .optional()?;
    match value {
        None => Ok(None),
        Some((kind, Some(length), Some(bytes)))
            if kind == "text"
                && length >= 0
                && length as usize <= max_bytes
                && bytes.len() == length as usize =>
        {
            String::from_utf8(bytes)
                .map(Some)
                .map_err(|_| BrokerOpError::InvalidStorageContext {
                    reason: format!("{field_label} {key} is not UTF-8").into_boxed_str(),
                })
        }
        Some(_) => Err(BrokerOpError::InvalidStorageContext {
            reason: format!(
                "{field_label} {key} is non-text or exceeds its {max_bytes}-byte inspection bound"
            )
            .into_boxed_str(),
        }),
    }
}

pub(in super::super) fn bounded_legacy_artifact_sweep_meta_get(
    store: &crate::BrokerStore,
    key: &str,
    max_bytes: usize,
) -> Result<Option<String>, BrokerOpError> {
    bounded_text_meta_get(store, key, max_bytes, "legacy artifact-sweep field")
}
