//! Explicit file operations and hex decoding.

use super::*;

pub(super) fn explicit_operations(
    revision: &ContributionRevision,
    base_state: &ProjectFileIdentityState,
) -> Result<Vec<FileOperation>, IdentityStoreError> {
    let mut path_by_id = BTreeMap::new();
    for file in base_state.files() {
        if path_by_id
            .insert(file.file_id.clone(), file.path.clone())
            .is_some()
        {
            return Err(IdentityStoreError::Corrupt(
                "base FileId mapping is not unique".into(),
            ));
        }
    }
    let mut operations = Vec::new();
    let mut split_destinations = BTreeMap::<FileId, Vec<Vec<u8>>>::new();
    for change in revision.source_changes() {
        let CanonicalValue::Object(object) = change else {
            return Err(IdentityStoreError::Corrupt(
                "source change is not an object".into(),
            ));
        };
        match text_field(object, "relation")? {
            "explicit_rename" => {
                let before = state_field(object, "before")?;
                let after = state_field(object, "after")?;
                operations.push(FileOperation::Rename {
                    from: before.0,
                    to: after.0,
                });
            }
            "explicit_copy" => {
                let after = state_field(object, "after")?;
                let sources = id_fields(object, "derived_from")?;
                if sources.len() != 1 {
                    return Err(IdentityStoreError::Corrupt(
                        "bounded copy history must name exactly one source FileId".into(),
                    ));
                }
                let from = path_by_id.get(&sources[0]).cloned().ok_or_else(|| {
                    IdentityStoreError::Corrupt(
                        "copy source FileId is absent from the exact base state".into(),
                    )
                })?;
                operations.push(FileOperation::Copy { from, to: after.0 });
            }
            "explicit_split" => {
                let after = state_field(object, "after")?;
                let sources = id_fields(object, "derived_from")?;
                if sources.len() != 1 {
                    return Err(IdentityStoreError::Corrupt(
                        "bounded split history must name exactly one source FileId".into(),
                    ));
                }
                split_destinations
                    .entry(sources[0].clone())
                    .or_default()
                    .push(after.0);
            }
            "same_path" | "new" | "removed" | "uncertain_rename" => {}
            _ => {
                return Err(IdentityStoreError::Corrupt(
                    "source change relation is outside the bounded replay profile".into(),
                ));
            }
        }
    }
    for (source, mut destinations) in split_destinations {
        let from = path_by_id.get(&source).cloned().ok_or_else(|| {
            IdentityStoreError::Corrupt(
                "split source FileId is absent from the exact base state".into(),
            )
        })?;
        destinations.sort();
        destinations.dedup();
        if destinations.len() < 2 {
            return Err(IdentityStoreError::Corrupt(
                "split history has fewer than two unique destinations".into(),
            ));
        }
        operations.push(FileOperation::Split {
            from,
            to: destinations,
        });
    }
    Ok(operations)
}

fn decode_lower_hex(text: &str) -> Result<Vec<u8>, IdentityStoreError> {
    if !text.len().is_multiple_of(2) {
        return Err(IdentityStoreError::Corrupt(
            "source change hex field has an odd number of digits".into(),
        ));
    }
    let mut bytes = Vec::with_capacity(text.len() / 2);
    for pair in text.as_bytes().as_chunks::<2>().0 {
        let high = lower_hex_nibble(pair[0]).ok_or_else(|| {
            IdentityStoreError::Corrupt("source change hex field is not lowercase hex".into())
        })?;
        let low = lower_hex_nibble(pair[1]).ok_or_else(|| {
            IdentityStoreError::Corrupt("source change hex field is not lowercase hex".into())
        })?;
        bytes.push((high << 4) | low);
    }
    Ok(bytes)
}

fn lower_hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    }
}

fn state_field(
    object: &Object,
    field: &'static str,
) -> Result<(Vec<u8>, EntryKind, [u8; 32], FileId), IdentityStoreError> {
    let Some(CanonicalValue::Object(state)) = object.get(field) else {
        return Err(IdentityStoreError::Corrupt(format!(
            "source change is missing the {field} state"
        )));
    };
    let path = decode_lower_hex(text_field(state, "path_hex")?)?;
    let kind = EntryKind::from_git_mode(text_field(state, "mode")?)
        .map_err(|error| IdentityStoreError::Corrupt(error.to_string()))?;
    let digest: [u8; 32] = decode_lower_hex(text_field(state, "content_sha256")?)?
        .try_into()
        .map_err(|_| IdentityStoreError::Corrupt("invalid content digest length".into()))?;
    let file_id = FileId::parse(text_field(state, "file_id")?)
        .map_err(|error| IdentityStoreError::Corrupt(error.to_string()))?;
    Ok((path, kind, digest, file_id))
}
