//! Regular-file sizes on disk.

use super::*;

pub(super) fn file_len(path: &Path) -> u64 {
    std::fs::metadata(path)
        .map(|metadata| metadata.len())
        .unwrap_or(0)
}

pub(super) fn directory_regular_file_bytes(root: &Path) -> Result<u64, String> {
    let mut paths = Vec::new();
    collect_regular_files(root, &mut paths)?;
    Ok(paths.iter().map(|path| file_len(path)).sum())
}

pub(super) fn collect_regular_files(root: &Path, output: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(format!("read generated graph directory: {error}")),
    };
    for entry in entries {
        let entry = entry.map_err(|error| error.to_string())?;
        let metadata = entry
            .file_type()
            .map_err(|error| format!("inspect generated graph output: {error}"))?;
        if metadata.is_symlink() {
            return Err("generated graph output contains a symlink".into());
        }
        if metadata.is_dir() {
            collect_regular_files(&entry.path(), output)?;
        } else if metadata.is_file() {
            output.push(entry.path());
        }
    }
    Ok(())
}
