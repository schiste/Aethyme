//! Materializing through one object reader.

use super::*;

#[cfg(unix)]
pub(super) fn materialize_with_reader(
    snapshot: &SourceSnapshot,
    dest: &Path,
    max_output_bytes: Option<usize>,
    mut read_content: impl FnMut(&ObjectDigest) -> Result<Vec<u8>, ArchiveError>,
) -> Result<(), ArchiveError> {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

    // Directories this call created. A directory that already exists but is
    // not in this set was created under another spelling and folded by the
    // filesystem: a collision, never a merge.
    let mut created: HashSet<Vec<u8>> = HashSet::new();
    let mut written_bytes = 0u64;
    for entry in snapshot.entries() {
        let path = entry.path();
        let components: Vec<&[u8]> = path.split(|b| *b == b'/').collect();
        let mut prefix = Vec::new();
        for component in &components[..components.len() - 1] {
            if !prefix.is_empty() {
                prefix.push(b'/');
            }
            prefix.extend_from_slice(component);
            if created.contains(&prefix) {
                continue;
            }
            let directory = dest.join(std::ffi::OsStr::from_bytes(&prefix));
            match std::fs::create_dir(&directory) {
                Ok(()) => {
                    created.insert(prefix.clone());
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    return Err(ArchiveError::MaterializationCollision {
                        path: prefix.clone(),
                    });
                }
                Err(source) => return Err(io(&directory, source)),
            }
        }
        let target = dest.join(std::ffi::OsStr::from_bytes(path));
        let digest = ObjectDigest(*entry.content_sha256());
        let bytes = read_content(&digest)?;
        if let Some(limit) = max_output_bytes {
            written_bytes = written_bytes
                .checked_add(bytes.len() as u64)
                .ok_or_else(|| reconstruction_limit("output_bytes", u64::MAX, limit))?;
            if written_bytes > limit as u64 {
                return Err(reconstruction_limit("output_bytes", written_bytes, limit));
            }
        }
        let collision = |error: std::io::Error| {
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                ArchiveError::MaterializationCollision {
                    path: path.to_vec(),
                }
            } else {
                io(&target, error)
            }
        };
        match entry.kind() {
            EntryKind::Symlink => {
                std::os::unix::fs::symlink(std::ffi::OsStr::from_bytes(&bytes), &target)
                    .map_err(collision)?;
            }
            kind => {
                let mode = if kind == EntryKind::Executable {
                    0o755
                } else {
                    0o644
                };
                let mut file = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(mode)
                    .open(&target)
                    .map_err(collision)?;
                file.write_all(&bytes)
                    .map_err(|source| io(&target, source))?;
                // The process umask may have narrowed the mode.
                std::fs::set_permissions(&target, std::fs::Permissions::from_mode(mode))
                    .map_err(|source| io(&target, source))?;
            }
        }
    }
    Ok(())
}
