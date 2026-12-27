//! Opening the queue files.

use super::*;

pub(super) fn read_state(file: &File, bytes: u64) -> io::Result<State> {
    if bytes > MAX_STATE_BYTES {
        return Err(io::Error::other("submit batch queue state is too large"));
    }
    Ok(serde_json::from_reader(file.take(MAX_STATE_BYTES + 1))?)
}

pub(super) fn queue_file(path: &Path, create: bool) -> io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true).write(create).create(create);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .mode(0o600);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other(
            "submit batch queue requires a regular file",
        ));
    }
    Ok(file)
}
