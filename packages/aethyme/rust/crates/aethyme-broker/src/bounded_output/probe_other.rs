//! Probe reads elsewhere.

use super::*;

#[cfg(not(any(unix, windows)))]
pub(super) enum ProbeStreamRead {
    Open,
    Closed,
}

#[cfg(not(any(unix, windows)))]
pub(super) fn set_probe_nonblocking<R>(_stream: &R) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "bounded child pipes are unavailable on this platform",
    ))
}

#[cfg(not(any(unix, windows)))]
pub(super) fn read_probe_stream<R: Read>(
    _stream: &mut R,
    _bytes: &mut Vec<u8>,
    _max_stream_bytes: usize,
    _deadline: Instant,
) -> io::Result<ProbeStreamRead> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "bounded child pipes are unavailable on this platform",
    ))
}
