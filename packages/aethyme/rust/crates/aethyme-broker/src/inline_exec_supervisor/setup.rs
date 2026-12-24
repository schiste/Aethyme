//! Environment and control descriptor setup.

use super::*;

#[cfg(unix)]
pub(super) fn validate_environment(environment: &[(String, String)]) -> io::Result<()> {
    for (name, value) in environment {
        if name.is_empty() || name.contains('=') || name.contains('\0') || value.contains('\0') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "supervisor environment contains an invalid variable",
            ));
        }
    }
    Ok(())
}

#[cfg(unix)]
pub(super) fn move_control_fd_above_stdio(
    stream: std::os::unix::net::UnixStream,
) -> io::Result<std::os::unix::net::UnixStream> {
    use std::os::fd::{AsRawFd as _, FromRawFd as _};

    // SAFETY: F_DUPFD_CLOEXEC duplicates the owned socket descriptor into a
    // new descriptor at or above 4 and marks that duplicate close-on-exec.
    let duplicate = unsafe { libc::fcntl(stream.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 4) };
    if duplicate < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fcntl returned a new, uniquely owned descriptor for this socket.
    Ok(unsafe { std::os::unix::net::UnixStream::from_raw_fd(duplicate) })
}
