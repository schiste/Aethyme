//! Validating a snapshot within its bounds.

use super::*;

/// Validate a retained snapshot using explicit caller-provided limits. The
/// manifest is bounded before parsing, entry count is checked before building
/// the parsed entry vector, and file bodies are read one at a time through the
/// no-follow, digest-verifying bounded reader. Output bytes are counted per
/// entry, even where multiple entries share one CAS object.
pub(crate) fn validate_snapshot_bounded(
    store: &CollaborationStore,
    id: &SourceSnapshotId,
    limits: ReconstructionLimits,
    mut inspect_content: impl FnMut(&[u8]),
) -> Result<ValidatedSnapshot, ArchiveError> {
    let _use = crate::collaboration_gc::archive_use(store).map_err(|source| ArchiveError::Io {
        path: crate::collaboration_gc::lock_path(store),
        source,
    })?;
    let _response = crate::collaboration_sensitive::response_use(store)?;
    let mut inspect_entry = |_: &SourceEntry, content: &[u8]| {
        inspect_content(content);
        Ok(())
    };
    validate_snapshot_bounded_inner(store, id, limits, &mut inspect_entry)
}

pub(super) fn validate_snapshot_bounded_inner(
    store: &CollaborationStore,
    id: &SourceSnapshotId,
    limits: ReconstructionLimits,
    inspect_content: &mut impl FnMut(&SourceEntry, &[u8]) -> Result<(), ArchiveError>,
) -> Result<ValidatedSnapshot, ArchiveError> {
    let retained =
        retained(store, id)?.ok_or_else(|| ArchiveError::NotRetained { id: id.to_string() })?;
    if retained.entry_count > limits.max_entries as u64 {
        return Err(reconstruction_limit(
            "entries",
            retained.entry_count,
            limits.max_entries,
        ));
    }
    if retained.content_bytes > limits.max_output_bytes as u64 {
        return Err(reconstruction_limit(
            "output_bytes",
            retained.content_bytes,
            limits.max_output_bytes,
        ));
    }

    validate_manifest_bounded_inner(store, id, None, Some(&retained), limits, inspect_content)
}

pub(super) fn validate_manifest_bounded_inner(
    store: &CollaborationStore,
    id: &SourceSnapshotId,
    expected: Option<&SourceSnapshot>,
    expected_retained: Option<&RetainedSnapshot>,
    limits: ReconstructionLimits,
    inspect_content: &mut impl FnMut(&SourceEntry, &[u8]) -> Result<(), ArchiveError>,
) -> Result<ValidatedSnapshot, ArchiveError> {
    let manifest_digest = ObjectDigest::of_snapshot(id);
    let manifest_size = object_size(store, &manifest_digest)?;
    if manifest_size > limits.max_manifest_bytes as u64 {
        return Err(reconstruction_limit(
            "manifest_bytes",
            manifest_size,
            limits.max_manifest_bytes,
        ));
    }
    let manifest = read_object_bounded(store, &manifest_digest, limits.max_manifest_bytes)?;
    check_manifest_entry_count(&manifest, limits)?;
    let corrupt = || ArchiveError::CorruptObject {
        digest: manifest_digest.hex(),
    };
    let snapshot = parse_manifest(&manifest).ok_or_else(corrupt)?;
    if snapshot.id() != *id
        || snapshot.manifest_bytes() != manifest
        || expected.is_some_and(|expected| expected != &snapshot)
    {
        return Err(corrupt());
    }
    validate_reconstruction_shape(&snapshot, limits)?;

    // First inspect every object length without allocating bodies. This makes
    // aggregate and per-file refusals happen before any file body is read.
    let mut output_bytes = 0u64;
    for entry in snapshot.entries() {
        let digest = ObjectDigest(*entry.content_sha256());
        let size = object_size(store, &digest)?;
        if size > limits.max_file_bytes as u64 {
            return Err(reconstruction_limit(
                "file_bytes",
                size,
                limits.max_file_bytes,
            ));
        }
        output_bytes = output_bytes.checked_add(size).ok_or_else(|| {
            reconstruction_limit("output_bytes", u64::MAX, limits.max_output_bytes)
        })?;
        if output_bytes > limits.max_output_bytes as u64 {
            return Err(reconstruction_limit(
                "output_bytes",
                output_bytes,
                limits.max_output_bytes,
            ));
        }
    }
    if expected_retained.is_some_and(|retained| {
        retained.entry_count != snapshot.entries().len() as u64
            || retained.content_bytes != output_bytes
    }) {
        return Err(corrupt());
    }

    // Then verify and inspect the actual bytes through the bounded reader.
    // The memory bound is one file body, not the whole output tree.
    let mut actual_output_bytes = 0u64;
    for entry in snapshot.entries() {
        let digest = ObjectDigest(*entry.content_sha256());
        let bytes = read_object_bounded(store, &digest, limits.max_file_bytes)?;
        if bytes.len() as u64 > limits.max_file_bytes as u64 {
            return Err(reconstruction_limit(
                "file_bytes",
                bytes.len() as u64,
                limits.max_file_bytes,
            ));
        }
        actual_output_bytes = actual_output_bytes
            .checked_add(bytes.len() as u64)
            .ok_or_else(|| {
                reconstruction_limit("output_bytes", u64::MAX, limits.max_output_bytes)
            })?;
        if actual_output_bytes > limits.max_output_bytes as u64 {
            return Err(reconstruction_limit(
                "output_bytes",
                actual_output_bytes,
                limits.max_output_bytes,
            ));
        }
        inspect_content(entry, &bytes)?;
    }
    if actual_output_bytes != output_bytes {
        return Err(corrupt());
    }

    Ok(ValidatedSnapshot {
        snapshot,
        output_bytes: actual_output_bytes,
    })
}
