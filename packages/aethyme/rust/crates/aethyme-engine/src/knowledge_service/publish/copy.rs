//! Bring the shards, the selection and the manifest back, the manifest last so
//! a reader never sees one that names a missing shard. Every byte is read once,
//! checked against the confirmed candidate, and only then written.
use super::*;
use std::io::Write;
#[cfg(test)]
mod tests;

const FAILED: Refusal = (
    "unavailable",
    "The catalogue could not be written here. Restore .aethyme/knowledge from Git and preview again.",
);
const ALTERED: Refusal = (
    "stale",
    "The temporary clone does not hold the confirmed candidate. Nothing was written; preview again.",
);

const BUSY: Refusal = (
    "unavailable",
    "Another writer holds the catalogue. Nothing was written; retry.",
);

/// The manifest and each shard by file name.
type Verified = (Vec<u8>, Vec<(String, Vec<u8>)>);

fn verified(clone: &Path, candidate: &str) -> Result<Verified, Refusal> {
    let from = clone.join(".aethyme/knowledge");
    let manifest = std::fs::read(from.join("manifest.json")).map_err(|_| ALTERED)?;
    if store::digest(&manifest) != candidate {
        return Err(ALTERED);
    }
    let parsed: Value = serde_json::from_slice(&manifest).map_err(|_| ALTERED)?;
    let mut shards = Vec::new();
    for hash in parsed["shards"].as_object().ok_or(ALTERED)?.values() {
        let hash = hash.as_str().unwrap_or_default();
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(ALTERED);
        }
        let name = format!("{hash}.jsonl");
        let bytes = std::fs::read(from.join(&name)).map_err(|_| ALTERED)?;
        if store::digest(&bytes) != hash {
            return Err(ALTERED);
        }
        shards.push((name, bytes));
    }
    if !store::load(clone).is_ok_and(|there| there.revision == candidate) {
        return Err(ALTERED);
    }
    Ok((manifest, shards))
}

/// `input` is the selection file as this confirmation read it. `between` runs
/// after the last look at the checkout and before the manifest is replaced.
pub(super) fn back(
    clone: &Path,
    root: &Path,
    base: &str,
    candidate: &str,
    selection: &Value,
    input: &[u8],
    between: impl FnOnce(),
) -> Result<usize, Refusal> {
    let _span = crate::phase_spans::span("knowledge_publish_copy");
    let (manifest, shards) = verified(clone, candidate)?;
    let to = root.join(".aethyme/knowledge");
    for dir in [root.join(".aethyme"), to.clone()] {
        if std::fs::symlink_metadata(dir).is_ok_and(|meta| !meta.is_dir()) {
            return Err(("denied", "The catalogue directory is a link or a file."));
        }
    }
    std::fs::create_dir_all(&to).map_err(|_| FAILED)?;
    // Held until this returns, so no approval or other publication can land
    // between these checks and the rename below.
    let _lock = store::writer_lock(root).map_err(|_| BUSY)?;
    if !store::load(root).is_ok_and(|here| here.revision == base) {
        return Err(("stale", "The catalogue changed here while publishing."));
    }
    let file = to.join("selection.json");
    let unedited = std::fs::symlink_metadata(&file).is_ok_and(|meta| meta.is_file())
        && std::fs::read(&file).is_ok_and(|now| now == input);
    if !unedited {
        return Err((
            "stale",
            "selection.json was edited while publishing. Nothing was written; preview again.",
        ));
    }
    for (name, bytes) in &shards {
        replace(&to, name, bytes)?;
    }
    let mut chosen = serde_json::to_vec_pretty(selection).map_err(|_| FAILED)?;
    chosen.push(b'\n');
    replace(&to, "selection.json", &chosen)?;
    between();
    // The names must be durable before a manifest refers to them.
    let directory = std::fs::File::open(&to).map_err(|_| FAILED)?;
    directory.sync_all().map_err(|_| FAILED)?;
    replace(&to, "manifest.json", &manifest)?;
    directory.sync_all().map_err(|_| FAILED)?;
    // Curation never deletes a shard, and neither does this. Say how many.
    let left = std::fs::read_dir(&to).into_iter().flatten().flatten();
    Ok(left
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| name.ends_with(".jsonl") && shards.iter().all(|(kept, _)| kept != name))
        .count())
}

/// Staged under a random name that is created new, so a planted link is never
/// followed. The rename replaces whatever has the target name.
fn replace(dir: &Path, name: &str, bytes: &[u8]) -> Result<(), Refusal> {
    let mut builder = tempfile::Builder::new();
    builder.prefix(".publish-");
    // The mode a plainly written file would get, before the umask.
    #[cfg(unix)]
    builder.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o666));
    let mut staged = builder.tempfile_in(dir).map_err(|_| FAILED)?;
    staged.write_all(bytes).map_err(|_| FAILED)?;
    staged.as_file().sync_all().map_err(|_| FAILED)?;
    staged.persist(dir.join(name)).map_err(|_| FAILED)?;
    Ok(())
}
