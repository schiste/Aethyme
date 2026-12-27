//! Reading gate pid files.

use super::*;

pub(super) fn open_gate_owner_lock_probe(path: &Path) -> std::io::Result<std::fs::File> {
    let before_path = std::fs::symlink_metadata(path)?;
    if before_path.file_type().is_symlink() || !before_path.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "owner lock is not a regular file",
        ));
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    let opened = file.metadata()?;
    let after_path = std::fs::symlink_metadata(path)?;
    if !same_gate_file_version(&before_path, &opened)
        || !same_gate_file_version(&opened, &after_path)
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "owner lock changed while it was opened",
        ));
    }
    Ok(file)
}

pub(super) fn read_gate_pidfile_until(
    path: &Path,
    expired: &mut impl FnMut() -> bool,
) -> Result<Option<GatePidRecord>, ()> {
    read_gate_pidfile_with_parser_until(path, expired, GatePidRecord::parse)
}

pub(super) fn read_gate_pidfile_with_parser_until(
    path: &Path,
    expired: &mut impl FnMut() -> bool,
    parse: fn(&str) -> Option<GatePidRecord>,
) -> Result<Option<GatePidRecord>, ()> {
    if expired() {
        return Err(());
    }
    let before_path = match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => metadata,
        _ => return Ok(None),
    };
    if before_path.len() > GATE_PIDFILE_READ_LIMIT_BYTES as u64 {
        return Ok(None);
    }
    let expected_len = usize::try_from(before_path.len()).map_err(|_| ())?;
    if expired() {
        return Err(());
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK);
    }
    let mut file = match options.open(path) {
        Ok(file) => file,
        Err(_) => return Ok(None),
    };
    let opened = file.metadata().map_err(|_| ())?;
    if !same_gate_file_version(&before_path, &opened) || expired() {
        return Err(());
    }
    let mut bytes = Vec::with_capacity(expected_len);
    let mut buffer = [0_u8; 8 * 1024];
    loop {
        if expired() {
            return Err(());
        }
        let count = file.read(&mut buffer).map_err(|_| ())?;
        if count == 0 {
            break;
        }
        if bytes.len().saturating_add(count) > GATE_PIDFILE_READ_LIMIT_BYTES {
            return Ok(None);
        }
        bytes.extend_from_slice(&buffer[..count]);
    }
    let after_open = file.metadata().map_err(|_| ())?;
    let after_path = std::fs::symlink_metadata(path).map_err(|_| ())?;
    if expired()
        || !same_gate_file_version(&opened, &after_open)
        || !same_gate_file_version(&opened, &after_path)
        || bytes.len() as u64 != opened.len()
    {
        return Err(());
    }
    let content = std::str::from_utf8(&bytes).map_err(|_| ())?;
    Ok(parse(content))
}
