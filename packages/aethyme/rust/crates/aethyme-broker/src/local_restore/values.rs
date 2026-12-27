//! Record schemas and values.

use super::*;

pub(super) fn schema(name: &str) -> Result<&'static RecordSchema, RestoreError> {
    match name {
        archive::RETAINED_SNAPSHOT_SCHEMA_NAME => Ok(&archive::RETAINED_SNAPSHOT_SCHEMA),
        archive::CONTRIBUTION_LINEAGE_SCHEMA_NAME => Ok(&archive::CONTRIBUTION_LINEAGE_SCHEMA),
        capture::CAPTURE_RECEIPT_SCHEMA_NAME => Ok(&capture::CAPTURE_RECEIPT_SCHEMA),
        context::CONTEXT_SCHEMA_NAME => Ok(&context::CONTEXT_SCHEMA),
        brief::BRIEF_SCHEMA_NAME => Ok(&brief::BRIEF_SCHEMA),
        _ => Err(RestoreError::Unsupported(name.into())),
    }
}

pub(super) fn record_value(
    bytes: &[u8],
    expected: &HistoricalRef,
) -> Result<serde_json::Value, RestoreError> {
    let decoder = schema(&expected.schema)?;
    let record = Record::decode(bytes, &[decoder])?;
    if record.id().as_str() != expected.id
        || record.canonical_bytes() != bytes
        || ObjectDigest::of(bytes).hex() != expected.object
    {
        return Err(invalid("historical record identity"));
    }
    if expected.schema == brief::BRIEF_SCHEMA_NAME {
        brief::Brief::from_record(bytes).map_err(|e| invalid(&e.to_string()))?;
    }
    Ok(serde_json::from_slice(bytes)?)
}

pub(super) fn sorted(values: &[String]) -> bool {
    values.windows(2).all(|pair| pair[0] < pair[1])
}

pub(super) fn text<'a>(value: &'a serde_json::Value, key: &str) -> Result<&'a str, RestoreError> {
    value
        .get(key)
        .and_then(|v| v.as_str())
        .ok_or_else(|| invalid("historical reference shape"))
}
