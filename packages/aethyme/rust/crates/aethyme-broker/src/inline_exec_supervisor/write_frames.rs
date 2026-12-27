//! Writing frames.

use super::*;

#[cfg(unix)]
pub(super) fn write_frame<T: serde::Serialize>(
    stream: &mut std::os::unix::net::UnixStream,
    value: &T,
) -> io::Result<()> {
    write_frame_until(stream, value, std::time::Instant::now() + READY_TIMEOUT)
}

#[cfg(unix)]
pub(super) fn write_frame_until<T: serde::Serialize>(
    stream: &mut std::os::unix::net::UnixStream,
    value: &T,
    deadline: std::time::Instant,
) -> io::Result<()> {
    let payload = serialize_frame_payload(value)?;
    let length = frame_length(&payload)?;
    with_nonblocking(stream, |stream| {
        write_all_until(stream, FRAME_MAGIC, deadline)?;
        write_all_until(stream, &length.to_be_bytes(), deadline)?;
        write_all_until(stream, &payload, deadline)
    })
}
