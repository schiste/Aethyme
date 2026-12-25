//! Reading and matching ownership markers.

use super::*;

pub(crate) fn read_marker(root: &Path) -> io::Result<WorktreeRootMarker> {
    read_marker_with_payload(root).map(|(marker, _)| marker)
}

pub(super) fn read_marker_with_payload(root: &Path) -> io::Result<(WorktreeRootMarker, Vec<u8>)> {
    real_directory(root)?;
    let path = root.join(WORKTREE_ROOT_MARKER);
    regular_file(&path)?;
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(invalid("worktree marker changed type"));
    }
    let mut bytes = Vec::new();
    file.take(MAX_RECORD_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    let marker = decode_marker(&bytes)?;
    Ok((marker, bytes))
}

pub(super) fn decode_marker(bytes: &[u8]) -> io::Result<WorktreeRootMarker> {
    if bytes.len() > MAX_RECORD_BYTES {
        return Err(invalid("worktree marker exceeds its byte limit"));
    }
    let marker: WorktreeRootMarker = serde_json::from_slice(bytes).map_err(invalid)?;
    if marker.schema_version != WORKTREE_ROOT_SCHEMA_VERSION
        || marker.repository_key.is_empty()
        || !marker.repository_root.is_absolute()
    {
        return Err(invalid("worktree marker identity or schema is invalid"));
    }
    Ok(marker)
}

pub(super) fn marker_matches(record: &RootRecord) -> io::Result<()> {
    let marker = read_marker(&record.root)?;
    marker_owner_matches(record, &marker)
}
