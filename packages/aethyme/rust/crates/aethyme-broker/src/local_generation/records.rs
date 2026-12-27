//! Record schemas and encoding.

use super::*;

pub(super) const fn schema(name: &'static str) -> RecordSchema {
    RecordSchema {
        name,
        fields: &[FieldSpec {
            name: "spec",
            required: true,
            kind: FieldKind::Opaque,
            capability: None,
        }],
        capabilities: &[],
    }
}

pub(super) fn record<T: Serialize>(
    schema: &'static RecordSchema,
    spec: &T,
) -> Result<Record, GenerationError> {
    Record::decode(
        &serde_json::to_vec(&serde_json::json!({"schema":schema.name,"spec":spec}))?,
        &[schema],
    )
    .map_err(|e| GenerationError::Invalid(e.to_string()))
}

pub(super) fn decode<T: serde::de::DeserializeOwned>(
    schema: &'static RecordSchema,
    expected: &RecordId,
    body: &[u8],
) -> Result<T, GenerationError> {
    let rec = Record::decode(body, &[schema]).map_err(|_| invalid("record schema"))?;
    if rec.id() != *expected || rec.canonical_bytes() != body {
        return Err(invalid("record digest or encoding"));
    }
    Ok(serde_json::from_value(
        serde_json::from_slice::<serde_json::Value>(body)?["spec"].clone(),
    )?)
}
