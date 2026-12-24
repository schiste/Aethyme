//! Verifying the tree on disk.

use super::*;

#[cfg(unix)]
pub(super) fn verify_tree(
    root: &Path,
    snapshot: &aethyme_contracts::experimental_v0::SourceSnapshot,
) -> Result<(), RestoreError> {
    use aethyme_contracts::experimental_v0::EntryKind;
    use std::io::Read;
    use std::os::unix::ffi::OsStringExt;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    crate::local_generation::check_private_directory(root)?;
    let wanted: BTreeSet<PathBuf> = snapshot
        .entries()
        .iter()
        .map(|e| root.join(std::ffi::OsString::from_vec(e.path().to_vec())))
        .collect();
    let mut found = BTreeSet::new();
    let mut directories = vec![root.to_path_buf()];
    let mut nodes = 0usize;
    while let Some(dir) = directories.pop() {
        if dir.canonicalize()? != dir || std::fs::symlink_metadata(&dir)?.file_type().is_symlink() {
            return Err(invalid("rehearsal path alias"));
        }
        for entry in std::fs::read_dir(dir)? {
            nodes += 1;
            if nodes > MAX_OBJECTS * 64 {
                return Err(invalid("rehearsal path budget"));
            }
            let path = entry?.path();
            let metadata = std::fs::symlink_metadata(&path)?;
            if metadata.file_type().is_symlink() {
                return Err(RestoreError::Unsupported("symlink rehearsal".into()));
            }
            if metadata.is_dir() {
                directories.push(path);
            } else if metadata.is_file() {
                found.insert(path);
            } else {
                return Err(invalid("rehearsal entry type"));
            }
        }
    }
    if found != wanted {
        return Err(invalid("rehearsal entry set"));
    }
    for entry in snapshot.entries() {
        let path = root.join(std::ffi::OsString::from_vec(entry.path().to_vec()));
        let metadata = std::fs::symlink_metadata(&path)?;
        if metadata.len() > MAX_OBJECT as u64
            || (metadata.mode() & 0o111 != 0) != (entry.kind() == EntryKind::Executable)
        {
            return Err(invalid("rehearsal file profile"));
        }
        let mut bytes = Vec::new();
        std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(path)?
            .take(MAX_OBJECT as u64 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() > MAX_OBJECT
            || ObjectDigest::of(&bytes) != ObjectDigest::from_bytes(*entry.content_sha256())
        {
            return Err(invalid("rehearsal source digest"));
        }
    }
    Ok(())
}

#[cfg(not(unix))]
pub(super) fn verify_tree(
    _: &Path,
    _: &aethyme_contracts::experimental_v0::SourceSnapshot,
) -> Result<(), RestoreError> {
    Err(RestoreError::Unsupported("native Unix rehearsal".into()))
}
