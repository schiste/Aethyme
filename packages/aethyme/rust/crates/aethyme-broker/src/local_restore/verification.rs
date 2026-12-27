//! Verifying a bundle from its bytes.

use super::*;

/// Validate completely before creating any native receiving binding or writing.
pub fn verify(bytes: &[u8], policy: &ReceiverPolicy) -> Result<VerifiedBundle, RestoreError> {
    policy.scope.validate()?;
    if bytes.len() > MAX_WIRE || ObjectDigest::of(bytes) != policy.bundle {
        return Err(RestoreError::Binding);
    }
    let offset = MAGIC.len();
    if !bytes.starts_with(MAGIC) || bytes.len() < offset + 8 {
        return Err(invalid("wire header"));
    }
    let length = u64::from_be_bytes(
        bytes[offset..offset + 8]
            .try_into()
            .map_err(|_| invalid("wire length"))?,
    );
    let length = usize::try_from(length).map_err(|_| invalid("manifest length"))?;
    if length > canonical_json::MAX_DOCUMENT_BYTES {
        return Err(invalid("manifest budget"));
    }
    let mut cursor = (offset + 8)
        .checked_add(length)
        .ok_or_else(|| invalid("manifest overflow"))?;
    let header_bytes = bytes
        .get(offset + 8..cursor)
        .ok_or_else(|| invalid("incomplete header"))?;
    if canonical_json::canonicalize(header_bytes)? != header_bytes {
        return Err(invalid("noncanonical header"));
    }
    let header: Header = serde_json::from_slice(header_bytes)?;
    if header.profile != PROFILE || header.scope != policy.scope {
        return Err(RestoreError::Binding);
    }
    header.scope.validate()?;
    if header.sources.is_empty()
        || header.sources.len() > MAX_SOURCES
        || header.records.len() > MAX_RECORDS
        || header.objects.len() > MAX_OBJECTS
        || !sorted(&header.sources)
        || !header.records.windows(2).all(|w| w[0].id < w[1].id)
        || !header.objects.windows(2).all(|w| w[0].digest < w[1].digest)
        || header.limitations
            != LIMITATIONS
                .iter()
                .map(|s| s.to_string())
                .collect::<Vec<_>>()
    {
        return Err(invalid("manifest limits or canonical selection"));
    }
    let mut objects = BTreeMap::new();
    let mut total = 0usize;
    for reference in &header.objects {
        let length = usize::try_from(reference.bytes).map_err(|_| invalid("object size"))?;
        total = total
            .checked_add(length)
            .ok_or_else(|| invalid("content overflow"))?;
        if length > MAX_OBJECT || total > MAX_CONTENT {
            return Err(invalid("content budget"));
        }
        let end = cursor
            .checked_add(length)
            .ok_or_else(|| invalid("object overflow"))?;
        let object = bytes
            .get(cursor..end)
            .ok_or_else(|| RestoreError::Missing(reference.digest.clone()))?;
        if ObjectDigest::of(object).hex() != reference.digest {
            return Err(invalid("object digest"));
        }
        objects.insert(reference.digest.clone(), object.to_vec());
        cursor = end;
    }
    if cursor != bytes.len() {
        return Err(invalid("trailing bytes"));
    }
    check_graph(&header, &objects)?;
    Ok(VerifiedBundle {
        digest: policy.bundle,
        header,
        objects,
    })
}

pub(super) fn read_bounded(
    store: &CollaborationStore,
    digest: &ObjectDigest,
) -> Result<Vec<u8>, RestoreError> {
    archive::read_object_bounded(store, digest, MAX_OBJECT).map_err(RestoreError::from)
}
