//! Exact reads and writes until a deadline.

use super::*;

#[cfg(unix)]
pub(super) fn read_exact_until(
    stream: &mut std::os::unix::net::UnixStream,
    mut remaining: &mut [u8],
    deadline: std::time::Instant,
    received_any: &mut bool,
) -> io::Result<()> {
    use std::io::Read as _;
    while !remaining.is_empty() {
        let timeout_ms = deadline_timeout_ms(deadline).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::TimedOut,
                "inline helper frame deadline elapsed",
            )
        })?;
        match poll_control(stream.as_raw_fd(), timeout_ms)? {
            ControlPoll::Readable if std::time::Instant::now() < deadline => {
                match stream.read(remaining) {
                    Ok(0) => {
                        return Err(io::Error::new(
                            io::ErrorKind::UnexpectedEof,
                            "inline helper closed its control channel mid-frame",
                        ));
                    }
                    Ok(count) => {
                        *received_any = true;
                        remaining = &mut remaining[count..];
                    }
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                    Err(error) => return Err(error),
                }
            }
            ControlPoll::Readable => {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "inline helper frame deadline elapsed",
                ));
            }
            ControlPoll::Closed => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "inline helper closed its control channel mid-frame",
                ));
            }
            ControlPoll::Writable => {
                return Err(io::Error::other("read poll returned writable readiness"));
            }
            ControlPoll::Pending => {}
        }
    }
    Ok(())
}

#[cfg(unix)]
pub(super) fn write_all_until(
    stream: &mut std::os::unix::net::UnixStream,
    mut remaining: &[u8],
    deadline: std::time::Instant,
) -> io::Result<()> {
    use std::io::Write as _;
    while !remaining.is_empty() {
        let timeout_ms = deadline_timeout_ms(deadline).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::TimedOut,
                "inline helper write deadline elapsed",
            )
        })?;
        match poll_writable(stream.as_raw_fd(), timeout_ms)? {
            ControlPoll::Writable if std::time::Instant::now() < deadline => {
                match stream.write(remaining) {
                    Ok(0) => {
                        return Err(io::Error::new(
                            io::ErrorKind::WriteZero,
                            "inline helper control channel stopped accepting bytes",
                        ));
                    }
                    Ok(count) => remaining = &remaining[count..],
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                    Err(error) => return Err(error),
                }
            }
            ControlPoll::Writable => {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "inline helper write deadline elapsed",
                ));
            }
            ControlPoll::Closed => {
                return Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "inline helper closed its control channel during a write",
                ));
            }
            ControlPoll::Readable => {
                return Err(io::Error::other("write poll returned readable readiness"));
            }
            ControlPoll::Pending => {}
        }
    }
    Ok(())
}

#[cfg(unix)]
fn deadline_timeout_ms(deadline: std::time::Instant) -> Option<i32> {
    let remaining = deadline.checked_duration_since(std::time::Instant::now())?;
    if remaining.is_zero() {
        return None;
    }
    let milliseconds = remaining.as_millis();
    let rounded = milliseconds
        + if remaining.subsec_nanos() % 1_000_000 != 0 {
            1
        } else {
            0
        };
    Some(rounded.clamp(1, i32::MAX as u128) as i32)
}

#[cfg(unix)]
pub(super) fn with_nonblocking<T>(
    stream: &mut std::os::unix::net::UnixStream,
    operation: impl FnOnce(&mut std::os::unix::net::UnixStream) -> io::Result<T>,
) -> io::Result<T> {
    // SAFETY: F_GETFL reads the status flags of the owned UnixStream descriptor.
    let flags = unsafe { libc::fcntl(stream.as_raw_fd(), libc::F_GETFL) };
    if flags < 0 {
        return Err(io::Error::last_os_error());
    }
    let was_nonblocking = flags & libc::O_NONBLOCK != 0;
    if !was_nonblocking {
        stream.set_nonblocking(true)?;
    }
    let result = operation(stream);
    let restore = if was_nonblocking {
        Ok(())
    } else {
        stream.set_nonblocking(false)
    };
    match (result, restore) {
        (Ok(value), Ok(())) => Ok(value),
        (Err(error), Ok(())) => Err(error),
        (Ok(_), Err(error)) => Err(error),
        (Err(error), Err(restore_error)) => {
            crate::warn_unrecorded(
                "restore inline helper socket mode",
                Err::<(), _>(restore_error),
            );
            Err(error)
        }
    }
}
