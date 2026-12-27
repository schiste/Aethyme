//! Polling the control socket.

use super::*;

#[cfg(unix)]
pub(super) enum ControlPoll {
    Readable,
    Writable,
    Closed,
    Pending,
}

#[cfg(unix)]
pub(super) fn poll_control(fd: RawFd, timeout_ms: i32) -> io::Result<ControlPoll> {
    poll_socket(fd, libc::POLLIN, timeout_ms)
}

#[cfg(unix)]
pub(super) fn poll_writable(fd: RawFd, timeout_ms: i32) -> io::Result<ControlPoll> {
    poll_socket(fd, libc::POLLOUT, timeout_ms)
}

#[cfg(unix)]
fn poll_socket(fd: RawFd, events: libc::c_short, timeout_ms: i32) -> io::Result<ControlPoll> {
    let mut descriptor = libc::pollfd {
        fd,
        events,
        revents: 0,
    };
    // SAFETY: `descriptor` is a valid single-element array for the duration of
    // poll, and the fd is owned by the helper's control UnixStream.
    let result = unsafe { libc::poll(&mut descriptor, 1, timeout_ms) };
    if result < 0 {
        let error = io::Error::last_os_error();
        if error.kind() == io::ErrorKind::Interrupted {
            return Ok(ControlPoll::Pending);
        }
        return Err(error);
    }
    if result == 0 {
        return Ok(ControlPoll::Pending);
    }
    if descriptor.revents & events != 0 {
        return Ok(if events == libc::POLLIN {
            ControlPoll::Readable
        } else {
            ControlPoll::Writable
        });
    }
    if descriptor.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0 {
        return Ok(ControlPoll::Closed);
    }
    Ok(ControlPoll::Pending)
}
