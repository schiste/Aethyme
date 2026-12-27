//! Decoding and scoping an input manifest.

use super::*;

pub(super) fn decode_input_manifest(
    bytes: &[u8],
    request_digest: &ObjectDigest,
    limits: DispatchLimits,
) -> Result<ResolutionInputManifest, ResolutionError> {
    if bytes.len() as u64 > limits.max_manifest_bytes
        || !bytes.starts_with(ASYNC_INPUT_MANIFEST_MAGIC)
    {
        return Err(invalid(
            "unsupported or oversized resolution input manifest",
        ));
    }
    let mut reader = ResponseReader {
        bytes,
        offset: ASYNC_INPUT_MANIFEST_MAGIC.len(),
    };
    if reader.take(32)? != request_digest.raw() {
        return Err(invalid(
            "resolution input manifest request binding mismatch",
        ));
    }
    let stored_limits = DispatchLimits {
        max_manifest_bytes: reader.u64()?,
        max_manifest_entries: reader.u64()?,
        max_file_bytes: reader.u64()?,
        max_total_input_bytes: reader.u64()?,
        max_response_bytes: reader.u64()?,
    }
    .validate()?;
    if stored_limits != limits {
        return Err(invalid("resolution input manifest limits mismatch"));
    }
    let count = reader.u32()? as usize;
    if count as u64 > limits.max_manifest_entries {
        return Err(invalid("resolution input manifest exceeds its entry limit"));
    }
    // Even an absent entry needs a snapshot id (71 bytes), a path, two
    // lengths, a marker and a size. Reject impossible counts before reserving.
    if count > bytes.len().saturating_sub(reader.offset) / 97 {
        return Err(invalid("truncated resolution input manifest"));
    }
    let mut entries = Vec::new();
    let mut seen = BTreeSet::new();
    let mut unique_sizes = BTreeMap::<[u8; 32], u64>::new();
    let mut total_unique_bytes = 0u64;
    for _ in 0..count {
        let snapshot_text = reader.string()?;
        let snapshot = SourceSnapshotId::parse(&snapshot_text)
            .map_err(|_| invalid("resolution input snapshot id is malformed"))?;
        let path = reader.string()?;
        let kind = match reader.byte()? {
            0 => None,
            1 => Some(EntryKind::Regular),
            2 => Some(EntryKind::Executable),
            3 => Some(EntryKind::Symlink),
            _ => return Err(invalid("resolution input entry kind is malformed")),
        };
        let size = reader.u64()?;
        let digest = if kind.is_some() {
            Some(reader.take(32)?.to_vec())
        } else {
            None
        };
        let sha256 = digest.map(|bytes| {
            let bytes: [u8; 32] = bytes.try_into().expect("digest is 32 bytes");
            hex(&bytes)
        });
        match (kind, sha256.as_deref()) {
            (None, None) if size == 0 => {}
            (Some(_), Some(digest)) if size <= limits.max_file_bytes => {
                let raw = parse_digest_hex(digest)?;
                if let Some(previous_size) = unique_sizes.get(&raw) {
                    if *previous_size != size {
                        return Err(invalid("input manifest has inconsistent digest sizes"));
                    }
                } else {
                    total_unique_bytes = total_unique_bytes
                        .checked_add(size)
                        .ok_or_else(|| invalid("input manifest byte count overflow"))?;
                    if total_unique_bytes > limits.max_total_input_bytes {
                        return Err(invalid("input manifest exceeds its total byte limit"));
                    }
                    unique_sizes.insert(raw, size);
                }
            }
            _ => return Err(invalid("input manifest file reference is incomplete")),
        }
        if !seen.insert((snapshot.clone(), path.clone())) {
            return Err(invalid("input manifest has duplicate snapshot paths"));
        }
        entries.push(InputManifestEntry {
            snapshot,
            path,
            kind,
            bytes: size,
            sha256,
        });
    }
    if reader.offset != bytes.len() {
        return Err(invalid("trailing bytes in resolution input manifest"));
    }
    Ok(ResolutionInputManifest {
        sha256: ObjectDigest::of(bytes).hex(),
        entries,
    })
}

pub(super) fn validate_manifest_scope(
    request: &ResolutionRequest,
    manifest: &ResolutionInputManifest,
) -> Result<(), ResolutionError> {
    let expected: BTreeSet<_> = visible_input_snapshots(request)
        .into_iter()
        .flat_map(|snapshot| {
            request
                .scope
                .iter()
                .map(move |path| (snapshot.clone(), path.clone()))
        })
        .collect();
    let found: BTreeSet<_> = manifest
        .entries
        .iter()
        .map(|entry| (entry.snapshot.clone(), entry.path.clone()))
        .collect();
    if found != expected || found.len() != manifest.entries.len() {
        return Err(invalid(
            "resolution input manifest scope differs from request",
        ));
    }
    Ok(())
}
