use super::*;
use timing::timed;

/// Rebuild from exact Git blobs without materializing another checkout.
pub fn from_blobs(bytes: &[u8], mut blob: impl FnMut(&str) -> Result<Vec<u8>>) -> Result<Snapshot> {
    let manifest: Manifest = timed("knowledge_manifest", || codec::read(bytes))?;
    let mut budget = 128 * 1024 * 1024usize;
    if manifest.schema_version != VERSION {
        return Err("upgrade client before opening authoritative inputs".into());
    }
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
            let entry: Entry = timed("knowledge_parse", || codec::read(row))?;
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
        revision: codec::digest(bytes),
    };
    timed("knowledge_validate", || snapshot.validate())?;
    Ok(snapshot)
}
