//! Non-blocking probe reads on Unix.

use super::*;

#[cfg(any(unix, windows))]
pub(super) enum ProbeStreamRead {
    Open,
    Closed,
}

#[cfg(unix)]
pub(super) fn set_probe_nonblocking<R: std::os::fd::AsRawFd>(stream: &R) -> io::Result<()> {
    let fd = stream.as_raw_fd();
    // SAFETY: F_GETFL only reads flags for the owned pipe descriptor.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags == -1 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: F_SETFL changes only the owned pipe's status flags.
    if unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(unix)]
pub(super) fn read_probe_stream<R: Read>(
    stream: &mut R,
    bytes: &mut Vec<u8>,
    max_stream_bytes: usize,
    deadline: Instant,
) -> io::Result<ProbeStreamRead> {
    let read_limit = max_stream_bytes
        .checked_add(1)
        .ok_or_else(|| io::Error::other("process output limit overflow"))?;
    let mut chunk = [0_u8; 4096];
    loop {
        if Instant::now() >= deadline {
            return Ok(ProbeStreamRead::Open);
        }
        let remaining = read_limit.saturating_sub(bytes.len());
        if remaining == 0 {
            return Ok(ProbeStreamRead::Open);
        }
        let read_len = chunk.len().min(remaining);
        match stream.read(&mut chunk[..read_len]) {
            Ok(0) => return Ok(ProbeStreamRead::Closed),
            Ok(count) => bytes.extend_from_slice(&chunk[..count]),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                return Ok(ProbeStreamRead::Open);
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
}
