//! Read and parse a holder record.

use super::*;

/// The record's bytes, only from a private regular file this user owns, not
/// through a symlink, and at most [`MAX_HOLDER_RECORD_BYTES`].
pub(super) fn read_holder_bytes(path: &Path) -> Option<Vec<u8>> {
    use std::io::Read as _;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK);
    }
    let file = options.open(path).ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        // SAFETY: geteuid takes no arguments and cannot fail.
        let euid = unsafe { libc::geteuid() };
        if metadata.uid() != euid || metadata.mode() & 0o022 != 0 || metadata.nlink() != 1 {
            return None;
        }
    }
    let mut bytes = Vec::new();
    file.take(MAX_HOLDER_RECORD_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() as u64 <= MAX_HOLDER_RECORD_BYTES).then_some(bytes)
}

/// A record is accepted only when every field is one this module writes:
/// its command must already be a clean label, so nothing read from the file
/// (escape sequences, control characters, paths) reaches an error or status.
pub(super) fn parse_holder(bytes: &[u8]) -> Option<WriterHolder> {
    let holder: WriterHolder = serde_json::from_slice(bytes).ok()?;
    let valid = holder.pid > 0
        && holder.since_ms > 0
        && !holder.command.is_empty()
        && holder.command.len() <= MAX_COMMAND_LABEL
        && sanitize_label(&holder.command) == holder.command;
    valid.then_some(holder)
}
