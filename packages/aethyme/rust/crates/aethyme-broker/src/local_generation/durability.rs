//! Writing and syncing to disk.

use super::*;

pub(crate) fn write_sync(path: &Path, bytes: &[u8]) -> Result<(), GenerationError> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

pub(crate) fn sync_tree(path: &Path) -> Result<(), GenerationError> {
    let m = std::fs::symlink_metadata(path)?;
    if m.file_type().is_symlink() {
        return Err(GenerationError::Incomplete);
    }
    if m.is_dir() {
        for child in std::fs::read_dir(path)? {
            sync_tree(&child?.path())?;
        }
        File::open(path)?.sync_all()?;
    } else if m.is_file() {
        File::open(path)?.sync_all()?;
    } else {
        return Err(GenerationError::Incomplete);
    }
    Ok(())
}
