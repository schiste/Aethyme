//! Collecting and encoding an export.

use super::*;

fn collect(
    store: &CollaborationStore,
    objects: &mut BTreeMap<String, Vec<u8>>,
    digest: &ObjectDigest,
) -> Result<(), RestoreError> {
    if objects.contains_key(&digest.hex()) {
        return Ok(());
    }
    if objects.len() >= MAX_OBJECTS {
        return Err(invalid("export object count"));
    }
    let bytes = read_bounded(store, digest)?;
    let total = objects.values().map(Vec::len).sum::<usize>();
    if total
        .checked_add(bytes.len())
        .is_none_or(|size| size > MAX_CONTENT)
    {
        return Err(invalid("export content budget"));
    }
    objects.insert(digest.hex(), bytes);
    Ok(())
}

/// Fresh native export authority and archive-use protection remain held until
/// the complete validated bytes have been published to this caller.
pub fn export(
    store: &CollaborationStore,
    owner: &ControllerOwner,
    scope: &Scope,
    selection: &Selection,
) -> Result<Vec<u8>, RestoreError> {
    let _epoch = target::authorize(store, owner)?;
    let _archive = gc::archive_use(store)?;
    let _response = crate::collaboration_sensitive::response_use(store)?;
    export_inner(store, scope, selection)
}

pub(super) fn export_inner(
    store: &CollaborationStore,
    scope: &Scope,
    selection: &Selection,
) -> Result<Vec<u8>, RestoreError> {
    scope.validate()?;
    if scope.origin != store.project().as_str() {
        return Err(RestoreError::Binding);
    }
    if selection.sources.is_empty()
        || selection.sources.len() > MAX_SOURCES
        || selection.records.len() > MAX_RECORDS
    {
        return Err(invalid("selection limits"));
    }
    let mut objects = BTreeMap::new();
    let mut sources = Vec::new();
    for id in &selection.sources {
        if archive::retained(store, id)?.is_none() {
            return Err(RestoreError::Missing(id.to_string()));
        }
        let digest = ObjectDigest::of_snapshot(id);
        let bytes = read_bounded(store, &digest)?;
        let snapshot =
            archive::parse_manifest(&bytes).ok_or_else(|| invalid("retained manifest"))?;
        if snapshot.id() != *id || snapshot.manifest_bytes() != bytes {
            return Err(invalid("retained manifest identity"));
        }
        collect(store, &mut objects, &digest)?;
        sources.push(id.to_string());
        for entry in snapshot.entries() {
            let digest = ObjectDigest::from_bytes(*entry.content_sha256());
            collect(store, &mut objects, &digest)?;
        }
    }
    sources.sort();
    if !sorted(&sources) {
        return Err(invalid("duplicate source selection"));
    }
    let mut records = Vec::new();
    for reference in &selection.records {
        let bytes = read_bounded(store, &reference.object)?;
        let value: serde_json::Value = serde_json::from_slice(&bytes)?;
        let selected = HistoricalRef {
            id: reference.id.to_string(),
            object: reference.object.hex(),
            schema: text(&value, "schema")?.into(),
        };
        record_value(&bytes, &selected)?;
        collect(store, &mut objects, &reference.object)?;
        records.push(selected);
    }
    records.sort_by(|a, b| a.id.cmp(&b.id));
    if !records.windows(2).all(|w| w[0].id < w[1].id) {
        return Err(invalid("duplicate record selection"));
    }
    let header = Header {
        profile: PROFILE.into(),
        scope: scope.clone(),
        sources,
        records,
        objects: objects
            .iter()
            .map(|(digest, bytes)| ObjectRef {
                digest: digest.clone(),
                bytes: bytes.len() as u64,
            })
            .collect(),
        limitations: LIMITATIONS.iter().map(|s| s.to_string()).collect(),
    };
    check_graph(&header, &objects)?;
    if objects.len() > MAX_OBJECTS
        || objects.values().any(|b| b.len() > MAX_OBJECT)
        || objects.values().map(Vec::len).sum::<usize>() > MAX_CONTENT
    {
        return Err(invalid("export content budget"));
    }
    let manifest = canonical(&header)?;
    let mut bytes = MAGIC.to_vec();
    bytes.extend_from_slice(&(manifest.len() as u64).to_be_bytes());
    bytes.extend_from_slice(&manifest);
    for object in objects.values() {
        bytes.extend_from_slice(object);
    }
    if bytes.len() > MAX_WIRE {
        return Err(invalid("export wire budget"));
    }
    // Apply the same complete decoder and closure contract on the real path.
    verify(
        &bytes,
        &ReceiverPolicy {
            bundle: ObjectDigest::of(&bytes),
            scope: scope.clone(),
        },
    )?;
    Ok(bytes)
}
