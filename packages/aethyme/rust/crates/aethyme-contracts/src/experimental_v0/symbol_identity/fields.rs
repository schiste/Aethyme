//! Typed readers for record members.

use super::*;

pub(super) fn record_id(
    record: &Record,
    field: &'static str,
) -> Result<RecordId, SymbolIdentityError> {
    RecordId::parse(required_text(record, field)?).map_err(Into::into)
}

pub(super) fn project_id(
    record: &Record,
    field: &'static str,
) -> Result<ProjectId, SymbolIdentityError> {
    ProjectId::parse(required_text(record, field)?).map_err(Into::into)
}

pub(super) fn source_id(
    record: &Record,
    field: &'static str,
) -> Result<SourceSnapshotId, SymbolIdentityError> {
    SourceSnapshotId::parse(required_text(record, field)?)
        .map_err(|_| SymbolIdentityError::InvalidField(field))
}

pub(super) fn required_text<'a>(
    record: &'a Record,
    field: &'static str,
) -> Result<&'a str, SymbolIdentityError> {
    let Some(Value::String(value)) = record.get(field) else {
        return Err(SymbolIdentityError::InvalidField(field));
    };
    if value.is_empty() || value.len() > MAX_SYMBOL_TEXT_BYTES {
        return Err(SymbolIdentityError::InvalidField(field));
    }
    Ok(value)
}
