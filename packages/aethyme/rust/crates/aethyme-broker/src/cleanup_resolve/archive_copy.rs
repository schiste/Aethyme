//! Copying file content into an archive.

use super::*;

/// Copy at most the byte length captured by the reviewed plan, then read one
/// extra byte to detect growth without writing beyond that plan.
#[cfg(test)]
pub(super) fn copy_expected_bytes_with_probe<R: Read, W: Write>(
    source: &mut R,
    target: &mut W,
    expected_bytes: u64,
) -> std::io::Result<String> {
    copy_expected_bytes_with_probe_until(source, target, expected_bytes, None)
}

fn copy_expected_bytes_with_probe_until<R: Read, W: Write>(
    source: &mut R,
    target: &mut W,
    expected_bytes: u64,
    deadline: Option<Instant>,
) -> std::io::Result<String> {
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; 64 * 1024];
    let mut remaining = expected_bytes;
    while remaining > 0 {
        check_archive_deadline_io(deadline)?;
        let limit = remaining.min(buffer.len() as u64) as usize;
        let read = source.read(&mut buffer[..limit])?;
        if read == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "source is shorter than its reviewed byte length",
            ));
        }
        target.write_all(&buffer[..read])?;
        hasher.update(&buffer[..read]);
        remaining -= read as u64;
    }

    check_archive_deadline_io(deadline)?;
    let mut probe = [0_u8; 1];
    if source.read(&mut probe)? != 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "source grew beyond its reviewed byte length",
        ));
    }
    Ok(format!("{:x}", hasher.finalize()))
}

pub(super) fn copy_regular_archive_file_until(
    source: &Path,
    archive_root: &Path,
    relative: &str,
    expected: &ArchivedFile,
    deadline: Option<Instant>,
) -> Result<(), String> {
    check_archive_deadline(deadline, "recovery archive file copy")?;
    let (mut source_file, source_metadata) =
        open_regular_file_no_follow(source).map_err(|error| {
            format!(
                "cannot open {} without following links: {error}",
                source.display()
            )
        })?;
    let mode = permission_mode(&source_metadata);
    if mode != expected.mode {
        return Err(format!("{} changed mode after review", expected.path));
    }
    let relative_path = Path::new(relative);
    let parent = relative_path.parent().unwrap_or_else(|| Path::new(""));
    let parent = ensure_archive_directory(archive_root, parent)?;
    let name = relative_path
        .file_name()
        .ok_or_else(|| format!("archive file path has no name: {relative:?}"))?;
    let target = parent.join(name);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut target_file = options
        .open(&target)
        .map_err(|error| format!("cannot create archive file {}: {error}", target.display()))?;
    let copied_sha256 = copy_expected_bytes_with_probe_until(
        &mut source_file,
        &mut target_file,
        expected.bytes,
        deadline,
    )
    .map_err(|error| format!("cannot copy {}: {error}", expected.path))?;
    let source_after = source_file
        .metadata()
        .map_err(|error| format!("cannot recheck {}: {error}", expected.path))?;
    if source_after.len() != expected.bytes
        || permission_mode(&source_after) != expected.mode
        || copied_sha256 != expected.sha256
    {
        return Err(format!("{} changed while it was archived", expected.path));
    }
    #[cfg(unix)]
    if let Some(mode) = expected.mode {
        use std::os::unix::fs::PermissionsExt;
        target_file
            .set_permissions(std::fs::Permissions::from_mode(mode))
            .map_err(|error| format!("cannot preserve mode for {}: {error}", expected.path))?;
    }
    target_file
        .sync_all()
        .map_err(|error| format!("cannot sync {}: {error}", expected.path))?;
    if permission_mode(
        &target_file
            .metadata()
            .map_err(|error| format!("cannot verify mode for {}: {error}", expected.path))?,
    ) != expected.mode
    {
        return Err(format!("{} mode did not copy intact", expected.path));
    }
    Ok(())
}

pub(super) fn archive_staging_nonce() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let sequence = ARCHIVE_STAGING_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    format!("{nanos:x}-{:x}-{sequence:x}", std::process::id())
}

pub(super) fn sync_archive_directory(_path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let mut options = std::fs::OpenOptions::new();
        options
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW);
        options.open(_path)?.sync_all()
    }
    #[cfg(not(unix))]
    {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "directory durability sync is unsupported on this platform",
        ))
    }
}
