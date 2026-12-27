//! Record ids and encoding.

use super::*;

pub(super) fn id(value: &str) -> Result<RecordId, BudgetError> {
    RecordId::parse(value).map_err(|e| BudgetError::Invalid(e.to_string()))
}

pub(super) fn record(spec: &impl Serialize) -> Result<Record, BudgetError> {
    let bytes = serde_json::to_vec(&serde_json::json!({"schema":SCHEMA_NAME,"spec":spec}))?;
    Record::decode(&bytes, &[&SCHEMA]).map_err(|e| BudgetError::Invalid(e.to_string()))
}

pub(super) fn decode<T: serde::de::DeserializeOwned>(
    key: &str,
    body: &[u8],
) -> Result<T, BudgetError> {
    let r = Record::decode(body, &[&SCHEMA]).map_err(|e| BudgetError::Invalid(e.to_string()))?;
    if r.id() != id(key)? || r.canonical_bytes() != body {
        return Err(BudgetError::Invalid("record digest".into()));
    }
    let v: serde_json::Value = serde_json::from_slice(body)?;
    Ok(serde_json::from_value(v["spec"].clone())?)
}
