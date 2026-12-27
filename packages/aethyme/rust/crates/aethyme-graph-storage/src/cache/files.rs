//! Reading, creating and replacing the files of an entry.

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::Path;

use super::durability::protect;

pub(super) fn read_regular_bounded(path: &Path, limit: u64) -> Result<Option<Vec<u8>>, String> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_file() && metadata.len() <= limit => metadata,
        Ok(_) => return Ok(None),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("inspect graph cache metadata: {error}")),
    };
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    File::open(path)
        .and_then(|mut file| file.read_to_end(&mut bytes))
        .map_err(|error| format!("read graph cache metadata: {error}"))?;
    Ok(Some(bytes))
}

pub(super) fn copy_new(source: &Path, target: &Path) -> Result<(), String> {
    let mut input =
        File::open(source).map_err(|error| format!("open graph cache source: {error}"))?;
    let mut output = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(target)
        .map_err(|error| format!("create graph cache artifact: {error}"))?;
    protect(target, false)?;
    std::io::copy(&mut input, &mut output)
        .map_err(|error| format!("copy graph cache artifact: {error}"))?;
    output
        .sync_all()
        .map_err(|error| format!("sync graph cache artifact: {error}"))
}

pub(super) fn write_new(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(path)
        .map_err(|error| format!("create graph cache metadata: {error}"))?;
    protect(path, false)?;
    file.write_all(bytes)
        .map_err(|error| format!("write graph cache metadata: {error}"))?;
    file.sync_all()
        .map_err(|error| format!("sync graph cache metadata: {error}"))
}

pub(super) fn replace_regular(source: &Path, target: &Path) -> Result<(), String> {
    match std::fs::symlink_metadata(target) {
        Ok(metadata) if metadata.file_type().is_file() => std::fs::remove_file(target)
            .map_err(|error| format!("replace graph cache file: {error}"))?,
        Ok(_) => return Err("graph cache destination is not a regular file".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(format!("inspect graph cache destination: {error}")),
    }
    std::fs::rename(source, target).map_err(|error| format!("publish graph cache file: {error}"))
}
