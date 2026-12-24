//! Canonical records of snapshots.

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

pub(super) fn encode(value: Value, schema: &'static RecordSchema) -> (Vec<u8>, RecordId) {
    let bytes = value.to_canonical_bytes();
    let id = Record::decode(&bytes, &[schema])
        .expect("archive records are valid by construction")
        .id();
    (bytes, id)
}

pub(super) fn snapshot_record(
    id: &SourceSnapshotId,
    entry_count: u64,
    content_bytes: u64,
    commit: &CommitOid,
    format: ObjectFormat,
) -> (Vec<u8>, RecordId) {
    encode(
        object(vec![
            ("schema", text(RETAINED_SNAPSHOT_SCHEMA_NAME)),
            ("snapshot", text(id.as_str())),
            (
                "entry_count",
                Value::Integer(i64::try_from(entry_count).expect("bounded by memory")),
            ),
            ("content_bytes", text(&content_bytes.to_string())),
            (
                "source",
                object(vec![
                    ("kind", text("git_commit")),
                    ("commit", text(commit.as_str())),
                    ("object_format", text(format.name())),
                ]),
            ),
        ]),
        &RETAINED_SNAPSHOT_SCHEMA,
    )
}
