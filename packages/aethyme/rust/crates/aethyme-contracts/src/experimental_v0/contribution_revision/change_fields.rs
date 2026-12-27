//! Typed readers for the members of one source change.

use super::*;

/// Parsed source file state: canonical raw path bytes.
pub(super) fn object_state(
    object: &Object,
    field: &'static str,
) -> Result<Option<(Vec<u8>, EntryKind, FileId)>, ContributionRevisionError> {
    match object.get(field) {
        None => Ok(None),
        Some(Value::Object(state)) => {
            const FIELDS: &[&str] = &["path_hex", "mode", "content_sha256", "file_id"];
            if state.iter().any(|(name, _)| !FIELDS.contains(&name)) {
                return Err(ContributionRevisionError::InvalidSourceChange);
            }
            let path = decode_hex(object_string(state, "path_hex")?, "path_hex")?;
            let mode = object_string(state, "mode")?;
            let kind = EntryKind::from_git_mode(mode)
                .map_err(|_| ContributionRevisionError::InvalidSourceChange)?;
            let content = decode_hex(object_string(state, "content_sha256")?, "content_sha256")?;
            let content: [u8; 32] = content
                .try_into()
                .map_err(|_| ContributionRevisionError::InvalidSourceChange)?;
            let file_id = FileId::parse(object_string(state, "file_id")?)?;
            SourceSnapshot::new([SourceEntry::from_content_digest(
                path.clone(),
                kind,
                content,
            )])?;
            Ok(Some((path, kind, file_id)))
        }
        _ => Err(ContributionRevisionError::InvalidSourceChange),
    }
}

pub(super) fn object_ids(
    object: &Object,
    field: &'static str,
) -> Result<Vec<FileId>, ContributionRevisionError> {
    match object.get(field) {
        Some(Value::Array(values)) => {
            if values.len() > MAX_REVISION_ARRAY_ENTRIES {
                return Err(ContributionRevisionError::TooManyReferences(values.len()));
            }
            values
                .iter()
                .map(|value| match value {
                    Value::String(id) => {
                        FileId::parse(id).map_err(ContributionRevisionError::Project)
                    }
                    _ => Err(ContributionRevisionError::InvalidSourceChange),
                })
                .collect()
        }
        _ => Err(ContributionRevisionError::InvalidSourceChange),
    }
}

pub(super) fn object_string<'a>(
    object: &'a Object,
    field: &'static str,
) -> Result<&'a str, ContributionRevisionError> {
    match object.get(field) {
        Some(Value::String(value)) => Ok(value),
        _ => Err(ContributionRevisionError::InvalidSourceChange),
    }
}

fn decode_hex(value: &str, field: &'static str) -> Result<Vec<u8>, ContributionRevisionError> {
    if (field == "path_hex" && value.len() > super::super::source_snapshot::MAX_PATH_BYTES * 2)
        || (field == "content_sha256" && value.len() != 64)
    {
        return Err(ContributionRevisionError::InvalidSourceChange);
    }
    let bytes = HEXLOWER
        .decode(value.as_bytes())
        .map_err(|_| ContributionRevisionError::InvalidSourceChange)?;
    if field == "content_sha256" && bytes.len() != 32 {
        return Err(ContributionRevisionError::InvalidSourceChange);
    }
    Ok(bytes)
}
