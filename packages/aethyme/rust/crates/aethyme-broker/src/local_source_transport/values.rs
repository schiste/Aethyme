//! Canonical encoding, ids and bindings.

use super::*;

pub(super) fn canonical<T: Serialize>(
    schema: &'static RecordSchema,
    value: &T,
) -> Result<Record, TransportError> {
    Record::decode(
        &serde_json::to_vec(&serde_json::json!({"schema":schema.name,"spec":value}))?,
        &[schema],
    )
    .map_err(|e| TransportError::Invalid(e.to_string()))
}

pub(super) fn parse_id(id: &str) -> Result<RecordId, TransportError> {
    RecordId::parse(id).map_err(|e| TransportError::Invalid(e.to_string()))
}

pub(super) fn scope(id: &RecordId) -> String {
    format!("local-source-transport:{}", id.as_str())
}

pub(super) fn remote_binding(carrier: &GitCarrier) -> Result<String, TransportError> {
    Ok(ObjectDigest::of(&serde_json::to_vec(&carrier.identity)?).hex())
}
