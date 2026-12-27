//! The one lock every writer of the catalogue pointer takes.
use super::Result;
use std::fs::File;
use std::path::Path;

/// Held from the last look at the manifest until it is replaced. It never
/// waits: a second writer is told to retry. Dropping the file releases it.
pub fn writer_lock(root: &Path) -> Result<File> {
    let directory = File::open(root).map_err(|e| e.to_string())?;
    directory
        .try_lock()
        .map_err(|_| "writer busy or unsupported directory lock")?;
    Ok(directory)
}
