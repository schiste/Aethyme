//! Building the input manifest of an attempt.

use super::*;

pub(super) fn attempt_inputs(request: &ResolutionRequest) -> (BTreeSet<String>, BTreeSet<String>) {
    let mut snapshots = BTreeSet::from([
        request.baseline.snapshot_id.to_string(),
        request.accumulator.snapshot_id.to_string(),
    ]);
    let mut contributions = BTreeSet::new();
    for member in request
        .decision_members
        .iter()
        .chain(&request.members)
        .chain(&request.contents)
    {
        contributions.insert(member.lineage.as_str().to_string());
        snapshots.insert(member.base.as_str().to_string());
        snapshots.insert(member.result.as_str().to_string());
    }
    (snapshots, contributions)
}

pub(super) fn visible_input_snapshots(request: &ResolutionRequest) -> BTreeSet<SourceSnapshotId> {
    let mut snapshots = BTreeSet::from([
        request.baseline.snapshot_id.clone(),
        request.accumulator.snapshot_id.clone(),
    ]);
    for member in request.members.iter().chain(&request.contents) {
        snapshots.insert(member.base.clone());
        snapshots.insert(member.result.clone());
    }
    snapshots
}

fn account_manifest_entry(
    encoded_size: &mut usize,
    snapshot: &SourceSnapshotId,
    path: &str,
    present: bool,
    max_bytes: usize,
) -> Result<(), ResolutionError> {
    let size = 8usize
        .checked_add(snapshot.as_str().len())
        .and_then(|size| size.checked_add(8))
        .and_then(|size| size.checked_add(path.len()))
        .and_then(|size| size.checked_add(1 + 8 + if present { 32 } else { 0 }))
        .ok_or_else(|| invalid("resolution input manifest size overflow"))?;
    *encoded_size = encoded_size
        .checked_add(size)
        .ok_or_else(|| invalid("resolution input manifest size overflow"))?;
    if *encoded_size > max_bytes {
        return Err(invalid("resolution input manifest exceeds its byte limit"));
    }
    Ok(())
}

pub(crate) fn build_input_manifest(
    store: &CollaborationStore,
    request: &ResolutionRequest,
    limits: DispatchLimits,
) -> Result<(Vec<u8>, ResolutionInputManifest), ResolutionError> {
    let limits = limits.validate()?;
    let snapshots = visible_input_snapshots(request);
    let manifest_entries = snapshots
        .len()
        .checked_mul(request.scope.len())
        .ok_or_else(|| invalid("resolution input manifest entry count overflow"))?;
    if manifest_entries as u64 > limits.max_manifest_entries {
        return Err(invalid("resolution input manifest exceeds its entry limit"));
    }
    let manifest_bytes_limit = usize::try_from(limits.max_manifest_bytes)
        .map_err(|_| invalid("resolution input manifest byte limit"))?;
    let file_bytes_limit = usize::try_from(limits.max_file_bytes)
        .map_err(|_| invalid("resolution input file byte limit"))?;
    let mut entries = Vec::new();
    let mut unique_sizes = BTreeMap::<[u8; 32], u64>::new();
    let mut total_unique_bytes = 0u64;
    let mut encoded_size = ASYNC_INPUT_MANIFEST_MAGIC
        .len()
        .checked_add(32 + 5 * 8 + 4)
        .ok_or_else(|| invalid("resolution input manifest size overflow"))?;
    if encoded_size > manifest_bytes_limit {
        return Err(invalid("resolution input manifest exceeds its byte limit"));
    }

    for snapshot_id in snapshots {
        let manifest_digest = ObjectDigest::of_snapshot(&snapshot_id);
        let manifest_bytes = collaboration_archive::read_object_bounded(
            store,
            &manifest_digest,
            manifest_bytes_limit,
        )?;
        let snapshot = collaboration_archive::parse_manifest(&manifest_bytes)
            .filter(|snapshot| {
                snapshot.id() == snapshot_id && snapshot.manifest_bytes() == manifest_bytes
            })
            .ok_or_else(|| ArchiveError::CorruptObject {
                digest: manifest_digest.hex(),
            })?;
        if snapshot.entries().len() as u64 > limits.max_manifest_entries {
            return Err(invalid("source snapshot exceeds the manifest entry limit"));
        }

        for path in &request.scope {
            let entry = snapshot
                .entries()
                .iter()
                .find(|entry| entry.path() == path.as_bytes());
            match entry {
                None => {
                    account_manifest_entry(
                        &mut encoded_size,
                        &snapshot_id,
                        path,
                        false,
                        manifest_bytes_limit,
                    )?;
                    entries.push(InputManifestEntry {
                        snapshot: snapshot_id.clone(),
                        path: path.clone(),
                        kind: None,
                        bytes: 0,
                        sha256: None,
                    });
                }
                Some(entry) => {
                    account_manifest_entry(
                        &mut encoded_size,
                        &snapshot_id,
                        path,
                        true,
                        manifest_bytes_limit,
                    )?;
                    let digest = ObjectDigest::from_bytes(*entry.content_sha256());
                    let size = collaboration_archive::object_size(store, &digest)?;
                    if size > limits.max_file_bytes {
                        return Err(invalid(format!(
                            "resolution input {} in {} exceeds its per-file byte limit",
                            path, snapshot_id
                        )));
                    }
                    if let Some(previous_size) = unique_sizes.get(&digest.raw()) {
                        if *previous_size != size {
                            return Err(invalid("one input digest has inconsistent object sizes"));
                        }
                    } else {
                        total_unique_bytes = total_unique_bytes
                            .checked_add(size)
                            .ok_or_else(|| invalid("resolution input byte count overflow"))?;
                        if total_unique_bytes > limits.max_total_input_bytes {
                            return Err(invalid(
                                "resolution inputs exceed their total unique byte limit",
                            ));
                        }
                        let content = collaboration_archive::read_object_bounded(
                            store,
                            &digest,
                            file_bytes_limit,
                        )?;
                        if content.len() as u64 != size {
                            return Err(invalid("resolution input size changed during inspection"));
                        }
                        unique_sizes.insert(digest.raw(), size);
                    }
                    entries.push(InputManifestEntry {
                        snapshot: snapshot_id.clone(),
                        path: path.clone(),
                        kind: Some(entry.kind()),
                        bytes: size,
                        sha256: Some(digest.hex()),
                    });
                }
            }
        }
    }

    let encoded = encode_input_manifest(
        &request.record().object,
        limits,
        &entries,
        manifest_bytes_limit,
    )?;
    let sha256 = ObjectDigest::of(&encoded).hex();
    Ok((encoded, ResolutionInputManifest { sha256, entries }))
}
