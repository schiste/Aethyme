//! Parsing a manifest within its limits.

use super::*;

/// Parse a #652 manifest back into a snapshot. The caller has already
/// checked that the bytes hash to the snapshot ID.
pub(crate) fn parse_manifest(bytes: &[u8]) -> Option<SourceSnapshot> {
    use aethyme_contracts::experimental_v0::source_snapshot::MANIFEST_HEADER;

    let mut rest = bytes.strip_prefix(MANIFEST_HEADER)?;
    let mut entries = Vec::new();
    while !rest.is_empty() {
        let end = rest.iter().position(|b| *b == 0)?;
        let record = &rest[..end];
        rest = &rest[end + 1..];
        let (mode, record) = record.split_at(record.iter().position(|b| *b == b' ')?);
        let record = &record[1..];
        let (hex, path) = record.split_at(record.iter().position(|b| *b == b' ')?);
        let path = &path[1..];
        let hex = std::str::from_utf8(hex).ok()?;
        if !is_lower_hex(hex, &[64]) {
            return None;
        }
        let mut digest = [0; 32];
        for (i, byte) in digest.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok()?;
        }
        let kind = EntryKind::from_git_mode(std::str::from_utf8(mode).ok()?).ok()?;
        entries.push(SourceEntry::from_content_digest(
            path.to_vec(),
            kind,
            digest,
        ));
    }
    SourceSnapshot::new(entries).ok()
}

pub(super) fn reconstruction_limit(
    resource: &'static str,
    observed: u64,
    limit: usize,
) -> ArchiveError {
    ArchiveError::ReconstructionLimit {
        resource,
        observed,
        limit: limit as u64,
    }
}

pub(super) fn validate_reconstruction_shape(
    snapshot: &SourceSnapshot,
    limits: ReconstructionLimits,
) -> Result<(), ArchiveError> {
    let entries = snapshot.entries();
    if entries.len() > limits.max_entries {
        return Err(reconstruction_limit(
            "entries",
            entries.len() as u64,
            limits.max_entries,
        ));
    }

    let mut nodes = 1usize; // The materialized snapshot root.
    if nodes > limits.max_nodes {
        return Err(reconstruction_limit(
            "nodes",
            nodes as u64,
            limits.max_nodes,
        ));
    }
    let mut previous_components: Vec<&[u8]> = Vec::new();
    for entry in entries {
        let path = entry.path();
        let depth = path.split(|byte| *byte == b'/').count();
        if depth > limits.max_path_depth {
            return Err(reconstruction_limit(
                "path_depth",
                depth as u64,
                limits.max_path_depth,
            ));
        }
        for component in path.split(|byte| *byte == b'/') {
            if component.len() > limits.max_component_bytes {
                return Err(reconstruction_limit(
                    "component_bytes",
                    component.len() as u64,
                    limits.max_component_bytes,
                ));
            }
        }
        let components: Vec<&[u8]> = path.split(|byte| *byte == b'/').collect();
        let directories = &components[..components.len().saturating_sub(1)];
        let shared_directories = previous_components
            .iter()
            .zip(directories)
            .take_while(|(previous, current)| previous == current)
            .count();
        let added_directories = directories.len().saturating_sub(shared_directories);
        nodes = nodes
            .checked_add(added_directories)
            .and_then(|count| count.checked_add(1))
            .ok_or_else(|| reconstruction_limit("nodes", u64::MAX, limits.max_nodes))?;
        if nodes > limits.max_nodes {
            return Err(reconstruction_limit(
                "nodes",
                nodes as u64,
                limits.max_nodes,
            ));
        }
        previous_components = components;
    }
    Ok(())
}

pub(super) fn check_manifest_entry_count(
    manifest: &[u8],
    limits: ReconstructionLimits,
) -> Result<(), ArchiveError> {
    if let Some(body) = manifest.strip_prefix(MANIFEST_HEADER) {
        let entries = body.iter().filter(|byte| **byte == 0).count();
        if entries > limits.max_entries {
            return Err(reconstruction_limit(
                "entries",
                entries as u64,
                limits.max_entries,
            ));
        }
    }
    Ok(())
}
