//! Encoding an input manifest.

use super::*;

pub(super) fn append_manifest_bytes(
    output: &mut Vec<u8>,
    bytes: &[u8],
    max_bytes: usize,
) -> Result<(), ResolutionError> {
    if output
        .len()
        .checked_add(bytes.len())
        .is_none_or(|length| length > max_bytes)
    {
        return Err(invalid("bounded payload exceeds its byte limit"));
    }
    output.extend_from_slice(bytes);
    Ok(())
}

fn append_manifest_string(
    output: &mut Vec<u8>,
    value: &str,
    max_bytes: usize,
) -> Result<(), ResolutionError> {
    let length = u64::try_from(value.len())
        .map_err(|_| invalid("resolution input manifest field is too large"))?;
    append_manifest_bytes(output, &length.to_be_bytes(), max_bytes)?;
    append_manifest_bytes(output, value.as_bytes(), max_bytes)
}

pub(super) fn entry_kind_name(kind: EntryKind) -> &'static str {
    match kind {
        EntryKind::Regular => "regular",
        EntryKind::Executable => "executable",
        EntryKind::Symlink => "symlink",
    }
}

pub(super) fn encode_input_manifest(
    request_digest: &ObjectDigest,
    limits: DispatchLimits,
    entries: &[InputManifestEntry],
    max_bytes: usize,
) -> Result<Vec<u8>, ResolutionError> {
    if entries.len() as u64 > limits.max_manifest_entries {
        return Err(invalid("resolution input manifest exceeds its entry limit"));
    }
    let mut output = Vec::new();
    append_manifest_bytes(&mut output, ASYNC_INPUT_MANIFEST_MAGIC, max_bytes)?;
    append_manifest_bytes(&mut output, &request_digest.raw(), max_bytes)?;
    for value in [
        limits.max_manifest_bytes,
        limits.max_manifest_entries,
        limits.max_file_bytes,
        limits.max_total_input_bytes,
        limits.max_response_bytes,
    ] {
        append_manifest_bytes(&mut output, &value.to_be_bytes(), max_bytes)?;
    }
    let count = u32::try_from(entries.len())
        .map_err(|_| invalid("resolution input manifest has too many entries"))?;
    append_manifest_bytes(&mut output, &count.to_be_bytes(), max_bytes)?;
    for entry in entries {
        append_manifest_string(&mut output, entry.snapshot.as_str(), max_bytes)?;
        append_manifest_string(&mut output, &entry.path, max_bytes)?;
        match (entry.kind, entry.sha256.as_deref()) {
            (None, None) if entry.bytes == 0 => {
                append_manifest_bytes(&mut output, &[0], max_bytes)?
            }
            (Some(kind), Some(digest)) => {
                append_manifest_bytes(
                    &mut output,
                    &[match kind {
                        EntryKind::Regular => 1,
                        EntryKind::Executable => 2,
                        EntryKind::Symlink => 3,
                    }],
                    max_bytes,
                )?;
                append_manifest_bytes(&mut output, &entry.bytes.to_be_bytes(), max_bytes)?;
                append_manifest_bytes(&mut output, &parse_digest_hex(digest)?, max_bytes)?;
            }
            _ => return Err(invalid("resolution input manifest entry is incomplete")),
        }
        if entry.kind.is_none() {
            append_manifest_bytes(&mut output, &0u64.to_be_bytes(), max_bytes)?;
        }
    }
    Ok(output)
}
