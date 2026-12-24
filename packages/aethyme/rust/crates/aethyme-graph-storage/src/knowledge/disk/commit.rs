//! Publishing immutable shards, then the manifest that names them.

use super::read_file;
use crate::disk::{WriteGuard, atomic_write_if};
use crate::knowledge::{Receipt, Result, Snapshot, codec};
use crate::{ensure_isolated_graph_write, write_guard::ensure_output_path};
use std::fs::File;
use std::path::Path;
use std::time::Instant;

pub(in crate::knowledge) fn publish(
    root: &Path,
    snapshot: &mut Snapshot,
    result: &mut Receipt,
    dry: bool,
    interrupt: bool,
) -> Result<()> {
    write(
        root,
        snapshot,
        result,
        dry,
        interrupt,
        ensure_isolated_graph_write,
    )
}

pub(super) fn write(
    root: &Path,
    snapshot: &mut Snapshot,
    result: &mut Receipt,
    dry: bool,
    interrupt: bool,
    guard: WriteGuard,
) -> Result<()> {
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    if !dry {
        guard(&root).map_err(|e| e.to_string())?;
    }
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
            atomic_write_if(&root, &dir.join(format!("{hash}.jsonl")), &bytes, guard)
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
        let directory_lock = File::open(&root).map_err(|e| e.to_string())?;
        directory_lock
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
        atomic_write_if(&root, &pointer, &manifest, guard).map_err(|e| e.to_string())?;
        directory.sync_all().map_err(|e| e.to_string())?;
        result.publication_hold_us = held.elapsed().as_micros();
    }
    Ok(())
}
