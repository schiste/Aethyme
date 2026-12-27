use super::*;
use timing::timed;
use verified::Marker;

/// Rebuild from exact Git blobs without materializing another checkout.
pub fn from_blobs(bytes: &[u8], blob: impl FnMut(&str) -> Result<Vec<u8>>) -> Result<Snapshot> {
    rebuild(bytes, blob, None)
}

/// With a `cache`, records of a revision already found canonical are only
/// parsed. Every other check runs on every call.
pub(super) fn rebuild(
    bytes: &[u8],
    mut blob: impl FnMut(&str) -> Result<Vec<u8>>,
    cache: Option<&Path>,
) -> Result<Snapshot> {
    let manifest: Manifest = timed("knowledge_manifest", || codec::read(bytes))?;
    let mut budget = 128 * 1024 * 1024usize;
    if manifest.schema_version != VERSION {
        return Err("upgrade client before opening authoritative inputs".into());
    }
    let revision = codec::digest(bytes);
    let marker = cache.and_then(|cache| Marker::of(cache, &revision));
    let known = timed("knowledge_marker", || {
        marker.as_ref().is_some_and(Marker::holds)
    });
    let mut entries = BTreeMap::new();
    for (domain, hash) in &manifest.shards {
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("invalid shard digest".into());
        }
        let shard = timed("knowledge_shard_read", || blob(&format!("{hash}.jsonl")))?;
        budget = budget
            .checked_sub(shard.len())
            .ok_or("knowledge snapshot exceeds read budget")?;
        if timed("knowledge_digest", || codec::digest(&shard)) != *hash || shard.is_empty() {
            return Err("edited or empty shard".into());
        }
        let mut previous = String::new();
        for row in shard.split_inclusive(|byte| *byte == b'\n') {
            let entry = record(row, known)?;
            if entry.domain()? != domain || previous >= entry.node.id {
                return Err("bad domain or record order".into());
            }
            previous = entry.node.id.clone();
            if entries.insert(previous.clone(), entry).is_some() {
                return Err("duplicate stable ID".into());
            }
        }
    }
    let snapshot = Snapshot {
        entries,
        manifest,
        revision,
    };
    timed("knowledge_validate", || snapshot.validate())?;
    if !known && let Some(marker) = marker {
        timed("knowledge_marker_write", || marker.record());
    }
    Ok(snapshot)
}

/// One record row. `known` rows were found canonical by this build before.
fn record(row: &[u8], known: bool) -> Result<Entry> {
    if !known {
        return timed("knowledge_parse", || codec::read(row));
    }
    timed("knowledge_parse_verified", || {
        let body = row.strip_suffix(b"\n").ok_or("missing terminal LF")?;
        serde_json::from_slice(body).map_err(|_| "unknown record type".to_string())
    })
}
