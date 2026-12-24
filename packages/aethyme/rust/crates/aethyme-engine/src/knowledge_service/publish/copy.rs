//! Bring the shards, the selection and the manifest back, the manifest last so
//! a reader never sees one that names a missing shard.
use super::*;

const FAILED: Refusal = (
    "unavailable",
    "The catalogue could not be written here. Restore .aethyme/knowledge from Git and preview again.",
);

pub(super) fn back(
    clone: &Path,
    root: &Path,
    base: &str,
    selection: &Value,
) -> Result<(), Refusal> {
    let _span = crate::phase_spans::span("knowledge_publish_copy");
    let (from, to) = (
        clone.join(".aethyme/knowledge"),
        root.join(".aethyme/knowledge"),
    );
    for dir in [root.join(".aethyme"), to.clone()] {
        if std::fs::symlink_metadata(dir).is_ok_and(|meta| !meta.is_dir()) {
            return Err(("denied", "The catalogue directory is a link or a file."));
        }
    }
    std::fs::create_dir_all(&to).map_err(|_| FAILED)?;
    let manifest = std::fs::read(from.join("manifest.json")).map_err(|_| FAILED)?;
    let parsed: Value = serde_json::from_slice(&manifest).map_err(|_| FAILED)?;
    for hash in parsed["shards"].as_object().ok_or(FAILED)?.values() {
        let hash = hash.as_str().unwrap_or_default();
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(FAILED);
        }
        let name = format!("{hash}.jsonl");
        let shard = std::fs::read(from.join(&name)).map_err(|_| FAILED)?;
        replace(&to, &name, &shard)?;
    }
    if !store::load(root).is_ok_and(|here| here.revision == base) {
        return Err(("stale", "The catalogue changed here while publishing."));
    }
    let mut chosen = serde_json::to_vec_pretty(selection).map_err(|_| FAILED)?;
    chosen.push(b'\n');
    replace(&to, "selection.json", &chosen)?;
    replace(&to, "manifest.json", &manifest)
}

fn replace(dir: &Path, name: &str, bytes: &[u8]) -> Result<(), Refusal> {
    let staged = dir.join(format!(".publish-{}.tmp", std::process::id()));
    let written =
        std::fs::write(&staged, bytes).and_then(|()| std::fs::rename(&staged, dir.join(name)));
    written.map_err(|_| {
        let _ = std::fs::remove_file(&staged);
        FAILED
    })
}
