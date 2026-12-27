//! Errors, the clock and the description of untracked files.

use super::*;

pub(super) fn io_error(path: &Path, source: std::io::Error) -> BrokerOpError {
    BrokerError::Io {
        path: path.to_path_buf(),
        source,
    }
    .into()
}

pub(super) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

/// Hash what an untracked path is, without following a link.
#[cfg(test)]
pub(super) fn describe_untracked(
    full: &Path,
    relative: &str,
) -> std::io::Result<Option<ArchivedFile>> {
    describe_untracked_until(full, relative, None)
}

pub(super) fn describe_untracked_until(
    full: &Path,
    relative: &str,
    deadline: Option<Instant>,
) -> std::io::Result<Option<ArchivedFile>> {
    check_archive_deadline_io(deadline)?;
    let metadata = std::fs::symlink_metadata(full)?;
    if metadata.file_type().is_symlink() {
        check_archive_deadline_io(deadline)?;
        let target = std::fs::read_link(full)?;
        check_archive_deadline_io(deadline)?;
        let mut hashed = b"symlink\0".to_vec();
        hashed.extend_from_slice(target.as_os_str().as_encoded_bytes());
        return Ok(Some(ArchivedFile {
            path: relative.to_owned(),
            bytes: 0,
            sha256: sha256_hex(&hashed),
            symlink: true,
            mode: None,
        }));
    }
    if !metadata.is_file() {
        return Ok(None);
    }
    let mut hasher = Sha256::new();
    let (mut file, opened_metadata) = open_regular_file_no_follow(full)?;
    let mode = permission_mode(&opened_metadata);
    let mut buffer = vec![0_u8; 64 * 1024];
    let mut bytes = 0_u64;
    loop {
        check_archive_deadline_io(deadline)?;
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        bytes = bytes.checked_add(read as u64).ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "file size overflows u64 while it was read",
            )
        })?;
        hasher.update(&buffer[..read]);
    }
    check_archive_deadline_io(deadline)?;
    let final_metadata = file.metadata()?;
    if final_metadata.len() != bytes || permission_mode(&final_metadata) != mode {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "file identity changed while it was read",
        ));
    }
    Ok(Some(ArchivedFile {
        path: relative.to_owned(),
        bytes,
        sha256: format!("{:x}", hasher.finalize()),
        symlink: false,
        mode,
    }))
}
