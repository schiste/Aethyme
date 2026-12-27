//! Loading and showing an import.

use super::*;

pub(super) fn load(
    store: &CollaborationStore,
    id: &RecordId,
) -> Result<(ImportSpec, VerifiedBundle), RestoreError> {
    let row: Option<(Vec<u8>, String, String, String, String)> = store
        .read_connection()
        .query_row(
            "SELECT body,header_sha256,bundle,target,epoch FROM local_imports WHERE id=?1",
            [id.as_str()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()?;
    let (body, header_digest, bundle_digest, target, epoch) =
        row.ok_or_else(|| RestoreError::Missing(id.to_string()))?;
    let record = Record::decode(&body, &[&IMPORT])?;
    if record.id() != *id
        || record.canonical_bytes() != body
        || read_bounded(store, &ObjectDigest::of(&body))? != body
    {
        return Err(invalid("historical receipt seal"));
    }
    let value: serde_json::Value = serde_json::from_slice(&body)?;
    let spec: ImportSpec = serde_json::from_value(value["spec"].clone())?;
    if spec.profile != PROFILE
        || spec.status != "historical_retained"
        || spec.header != header_digest
        || spec.bundle != bundle_digest
        || spec.target != target
        || spec.epoch != epoch
        || spec.receiver != store.project().as_str()
    {
        return Err(invalid("historical receipt binding"));
    }
    let header = read_bounded(store, &digest(&header_digest)?)?;
    let manifest: Header = serde_json::from_slice(&header)?;
    if canonical(&manifest)? != header
        || manifest.scope != spec.scope
        || manifest.sources.len() != spec.sources
        || manifest.records.len() != spec.records
        || manifest.limitations != spec.limitations
    {
        return Err(invalid("historical header binding"));
    }
    let mut wire = MAGIC.to_vec();
    wire.extend_from_slice(&(header.len() as u64).to_be_bytes());
    wire.extend_from_slice(&header);
    let mut content = 0usize;
    if manifest.objects.len() > MAX_OBJECTS {
        return Err(invalid("historical object count"));
    }
    for object in &manifest.objects {
        content = content
            .checked_add(
                usize::try_from(object.bytes).map_err(|_| invalid("historical object size"))?,
            )
            .ok_or_else(|| invalid("historical size overflow"))?;
        if object.bytes > MAX_OBJECT as u64 || content > MAX_CONTENT {
            return Err(invalid("historical content budget"));
        }
        let bytes = read_bounded(store, &digest(&object.digest)?)?;
        if bytes.len() as u64 != object.bytes {
            return Err(invalid("historical object size"));
        }
        wire.extend_from_slice(&bytes);
    }
    let bundle = verify(
        &wire,
        &ReceiverPolicy {
            bundle: digest(&spec.bundle)?,
            scope: spec.scope.clone(),
        },
    )?;
    Ok((spec, bundle))
}

pub fn show(store: &CollaborationStore, id: &RecordId) -> Result<HistoricalImport, RestoreError> {
    let _archive = gc::archive_use(store)?;
    let _response = crate::collaboration_sensitive::response_use(store)?;
    let (_, bundle) = load(store, id)?;
    Ok(HistoricalImport {
        id: id.clone(),
        bundle: bundle.digest,
        scope: bundle.header.scope,
        sources: bundle
            .header
            .sources
            .iter()
            .map(|s| SourceSnapshotId::parse(s).map_err(|_| invalid("source identity")))
            .collect::<Result<_, _>>()?,
        records: bundle
            .header
            .records
            .iter()
            .map(|r| {
                Ok(RecordRef {
                    id: RecordId::parse(&r.id).map_err(|_| invalid("record identity"))?,
                    object: digest(&r.object)?,
                })
            })
            .collect::<Result<_, RestoreError>>()?,
        limitations: bundle.header.limitations,
    })
}
