//! Writing and reading this module's records.

use super::*;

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

pub(super) fn store_record(
    store: &CollaborationStore,
    schema: &'static RecordSchema,
    members: Vec<(&str, Value)>,
) -> Result<RecordRef, ResolutionError> {
    let bytes = object(members).to_canonical_bytes();
    let id = Record::decode(&bytes, &[schema])
        .map_err(|error| invalid(format!("{}: {error}", schema.name)))?
        .id();
    let object = collaboration_archive::put_object(store, &bytes)?;
    Ok(RecordRef { id, object })
}

/// Read back a record this module wrote, refusing one whose bytes do not
/// decode to its ID.
pub fn read_record(
    store: &CollaborationStore,
    record: &RecordRef,
) -> Result<Record, ResolutionError> {
    let bytes = collaboration_archive::read_object(store, &record.object)?;
    let decoded = Record::decode(
        &bytes,
        &[
            &CANDIDATE_MANIFEST_SCHEMA,
            &RESOLUTION_REQUEST_SCHEMA,
            &SYNTHESIZED_GROUP_SCHEMA,
        ],
    )
    .map_err(|error| invalid(format!("record: {error}")))?;
    if decoded.id() != record.id {
        return Err(ResolutionError::Archive(ArchiveError::CorruptObject {
            digest: record.object.hex(),
        }));
    }
    Ok(decoded)
}
