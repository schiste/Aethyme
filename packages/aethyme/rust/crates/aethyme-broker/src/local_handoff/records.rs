//! Record schemas, encoding and pins.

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
) -> Result<Record, HandoffError> {
    Record::decode(
        &serde_json::to_vec(&serde_json::json!({"schema":schema.name,"spec":spec}))?,
        &[schema],
    )
    .map_err(HandoffError::from)
}

pub(super) fn decode<T: for<'de> Deserialize<'de>>(
    schema: &'static RecordSchema,
    expected: &str,
    bytes: &[u8],
) -> Result<T, HandoffError> {
    let r = Record::decode(bytes, &[schema])?;
    if r.id().as_str() != expected || r.canonical_bytes() != bytes {
        return Err(invalid("journal identity"));
    }
    let value: serde_json::Value = serde_json::from_slice(bytes)?;
    Ok(serde_json::from_value(value["spec"].clone())?)
}

pub(super) fn pin(
    conn: &rusqlite::Connection,
    digest: &archive::ObjectDigest,
    holder: &str,
) -> Result<(), HandoffError> {
    conn.execute("INSERT INTO object_pins(class,object_sha256,holder,created_ms) VALUES('cited_evidence',?1,?2,?3)",params![digest.hex(),holder,now()?])?;
    Ok(())
}
