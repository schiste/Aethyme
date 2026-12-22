use super::*;
use crate::{disk::atomic_write, write_guard::ensure_output_path};
use std::fs::{self, File};
use std::time::Instant;

fn read_file(root: &Path, path: &Path) -> Result<Vec<u8>> {
    ensure_output_path(root, path).map_err(|e| e.to_string())?;
    if fs::metadata(path).map_err(|e| e.to_string())?.len() > 32 * 1024 * 1024 {
        return Err("knowledge file exceeds 32 MiB".into());
    }
    fs::read(path).map_err(|e| e.to_string())
}

pub(super) fn load(root: &Path) -> Result<Snapshot> {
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
    let bytes = read_file(root, &pointer)?;
    reuse::read(root, &dir, bytes)
}

mod reuse;
pub use reuse::ReadSession;
mod rebuild;
pub use rebuild::from_blobs;

type Publish = fn(&Path, &mut Snapshot, &mut Receipt, bool, bool) -> Result<()>;

pub(super) fn transaction(
    root: &Path,
    request: &Request,
    dry: bool,
    interrupt: bool,
) -> Result<Receipt> {
    transaction_with(root, request, dry, interrupt, publish)
}

pub(super) fn transaction_with(
    root: &Path,
    request: &Request,
    dry: bool,
    interrupt: bool,
    publish: Publish,
) -> Result<Receipt> {
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    let started = Instant::now();
    let mut snapshot = load(&root)?;
    let mut result = Receipt {
        revision: snapshot.revision.clone(),
        recovery_us: started.elapsed().as_micros(),
        ..Default::default()
    };
    let key = codec::digest(request.idempotency_key.as_bytes());
    let fingerprint = codec::digest(&codec::line(request)?);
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
    publish(&root, &mut snapshot, &mut result, dry, interrupt)?;
    Ok(result)
}

pub(super) fn publish(
    root: &Path,
    snapshot: &mut Snapshot,
    result: &mut Receipt,
    dry: bool,
    interrupt: bool,
) -> Result<()> {
    if !dry {
        let root = root.canonicalize().map_err(|e| e.to_string())?;
        crate::ensure_isolated_graph_write(&root).map_err(|e| e.to_string())?;
    }
    write(root, snapshot, result, dry, interrupt)
}

/// Callers must have checked that this checkout may be written.
pub(super) fn write(
    root: &Path,
    snapshot: &mut Snapshot,
    result: &mut Receipt,
    dry: bool,
    interrupt: bool,
) -> Result<()> {
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    snapshot
        .manifest
        .shards
        .retain(|domain, _| snapshot.entries.contains_key(domain));
    let serial = Instant::now();
    let shards = snapshot.shards()?;
    let manifest = codec::line(&snapshot.manifest)?;
    result.serialization_us = serial.elapsed().as_micros();
    result.revision = codec::digest(&manifest);
    result.bytes_written = manifest.len();
    let dir = root.join(".aethyme/knowledge");
    for (hash, bytes) in shards {
        result.records_rewritten += bytes.iter().filter(|b| **b == b'\n').count();
        result.bytes_written += bytes.len();
        if !dry {
            atomic_write(&root, &dir.join(format!("{hash}.jsonl")), &bytes)
                .map_err(|e| e.to_string())?;
        }
    }
    if !dry {
        let directory = File::open(&dir).map_err(|e| e.to_string())?;
        directory.sync_all().map_err(|e| e.to_string())?;
        if interrupt {
            return Err("interrupted before manifest publication".into());
        }
        // Only the final compare and rename serialize. Shards are immutable.
        let guard = File::open(&root).map_err(|e| e.to_string())?;
        guard
            .try_lock()
            .map_err(|_| "writer busy or unsupported directory lock")?;
        let held = Instant::now();
        let pointer = dir.join("manifest.json");
        ensure_output_path(&root, &pointer).map_err(|e| e.to_string())?;
        let observed = if pointer.try_exists().map_err(|e| e.to_string())? {
            codec::digest(&read_file(&root, &pointer)?)
        } else {
            "initial".into()
        };
        if observed != snapshot.revision {
            return Err("publication race: reload and reconcile".into());
        }
        atomic_write(&root, &pointer, &manifest).map_err(|e| e.to_string())?;
        directory.sync_all().map_err(|e| e.to_string())?;
        result.publication_hold_us = held.elapsed().as_micros();
    }
    Ok(())
}
