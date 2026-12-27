//! Publishing one object file.

use super::*;

pub(crate) fn object_path(store: &CollaborationStore, digest: &ObjectDigest) -> PathBuf {
    let hex = digest.hex();
    objects_dir(store).join(&hex[..2]).join(&hex[2..])
}

/// Create `path` and any missing parents privately, and make its entry in
/// its parent durable.
///
/// The parent is flushed even when the directory already exists: another
/// writer may have created it and not yet flushed the entry, and this
/// writer's index row must not become durable before the directory that
/// holds its objects does.
pub(super) fn ensure_dir(path: &Path) -> Result<(), ArchiveError> {
    if path.is_dir() {
        if let Some(parent) = path.parent() {
            sync_directory(parent)?;
        }
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        ensure_dir(parent)?;
    }
    match std::fs::create_dir(path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            if let Some(parent) = path.parent() {
                sync_directory(parent)?;
            }
            return Ok(());
        }
        Err(source) => return Err(io(path, source)),
    }
    crate::host_state::protect_host_state_path(path, true).map_err(|source| io(path, source))?;
    if let Some(parent) = path.parent() {
        sync_directory(parent)?;
    }
    Ok(())
}

/// SHA-256 of a file's current bytes.
pub(crate) fn hash_file(path: &Path) -> Result<ObjectDigest, ArchiveError> {
    let mut file = std::fs::File::open(path).map_err(|source| io(path, source))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 64 * 1024];
    loop {
        let read = file.read(&mut buffer).map_err(|source| io(path, source))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(ObjectDigest(hasher.finalize().into()))
}

pub(super) fn reuse_if_present(
    store: &CollaborationStore,
    digest: ObjectDigest,
) -> Result<bool, ArchiveError> {
    let target = object_path(store, &digest);
    if !target.try_exists().map_err(|source| io(&target, source))? {
        return Ok(false);
    }
    let fan_out = target.parent().expect("object paths have a parent");
    ensure_dir(fan_out)?;
    reuse_object(&target, fan_out, digest)?;
    Ok(true)
}
