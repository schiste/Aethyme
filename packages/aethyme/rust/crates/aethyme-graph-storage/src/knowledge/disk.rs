use super::timing;
use super::*;
use crate::disk::WriteGuard;
use crate::{ensure_isolated_graph_write, write_guard::ensure_output_path};
use std::fs;
use std::path::PathBuf;
use std::time::Instant;

fn read_file(root: &Path, path: &Path) -> Result<Vec<u8>> {
    ensure_output_path(root, path).map_err(|e| e.to_string())?;
    if fs::metadata(path).map_err(|e| e.to_string())?.len() > 32 * 1024 * 1024 {
        return Err("knowledge file exceeds 32 MiB".into());
    }
    fs::read(path).map_err(|e| e.to_string())
}

pub(super) fn load(root: &Path, cache: Option<PathBuf>) -> Result<Snapshot> {
    let dir = root.join(".aethyme/knowledge");
    let pointer = dir.join("manifest.json");
    ensure_output_path(root, &pointer).map_err(|e| e.to_string())?;
    if !pointer.try_exists().map_err(|e| e.to_string())? {
        return Ok(Snapshot {
            revision: "initial".into(),
            manifest: Manifest {
                schema_version: VERSION,
                ..Default::default()
            },
            ..Default::default()
        });
    }
    let bytes = timing::timed("knowledge_manifest", || read_file(root, &pointer))?;
    reuse::read(root, &dir, bytes, cache.as_deref())
}

mod reuse;
pub use reuse::ReadSession;
mod rebuild;
pub use rebuild::from_blobs;
use rebuild::rebuild;
mod verified;
pub use verified::load_served;

mod commit;
pub(super) use commit::publish;
use commit::write;

pub(super) fn transaction(
    root: &Path,
    request: &Request,
    dry: bool,
    interrupt: bool,
) -> Result<Receipt> {
    transaction_if(root, request, dry, interrupt, ensure_isolated_graph_write)
}

pub(super) fn transaction_if(
    root: &Path,
    request: &Request,
    dry: bool,
    interrupt: bool,
    guard: WriteGuard,
) -> Result<Receipt> {
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    let started = Instant::now();
    let mut snapshot = load(&root, None)?;
    let mut result = Receipt {
        revision: snapshot.revision.clone(),
        recovery_us: started.elapsed().as_micros(),
        ..Default::default()
    };
    let key = codec::digest(request.idempotency_key.as_bytes());
    // A request too large for one canonical document is identified by its
    // canonical changes. One that fits keeps the fingerprint it always had.
    let fingerprint = match codec::line(request) {
        Ok(line) => codec::digest(&line),
        Err(_) => {
            let mut parts = codec::digest(request.expected_revision.as_bytes()) + &key;
            for change in &request.changes {
                parts.push_str(&codec::digest(&codec::line(change)?));
            }
            codec::digest(parts.as_bytes())
        }
    };
    if let Some(previous) = snapshot.manifest.requests.get(&key) {
        if *previous != fingerprint {
            return Err("idempotency key reused for another operation".into());
        }
        result.duplicate = true;
        return Ok(result);
    }
    if request.expected_revision != snapshot.revision {
        return Err("revision mismatch".into());
    }
    if request.idempotency_key.trim().is_empty() || request.changes.is_empty() {
        return Err("empty request".into());
    }
    for change in &request.changes {
        if let Some(description) = snapshot.apply(change)? {
            result.diff.push(description)
        }
    }
    if result.diff.is_empty() {
        return Ok(result);
    }
    snapshot.validate()?;
    snapshot.manifest.requests.insert(key, fingerprint);
    write(&root, &mut snapshot, &mut result, dry, interrupt, guard)?;
    Ok(result)
}
