//! Reading the fields of a record.

use super::*;

pub(super) fn record_id(record: &Record, field: &str) -> Option<RecordId> {
    let Value::String(encoded) = record.get(field)? else {
        return None;
    };
    RecordId::parse(encoded).ok()
}

pub(super) fn project_id(record: &Record, field: &str) -> Option<ProjectId> {
    let Value::String(encoded) = record.get(field)? else {
        return None;
    };
    ProjectId::parse(encoded).ok()
}

pub(super) fn text<'a>(record: &'a Record, field: &str) -> Option<&'a str> {
    match record.get(field)? {
        Value::String(value) => Some(value),
        _ => None,
    }
}

pub(super) fn string_set(record: &Record, field: &str) -> Option<Vec<RecordId>> {
    let Value::Array(values) = record.get(field)? else {
        return None;
    };
    values
        .iter()
        .map(|value| match value {
            Value::String(value) => RecordId::parse(value).ok(),
            _ => None,
        })
        .collect()
}
