//! Reading frames.

use super::*;

#[cfg(unix)]
pub(super) fn read_frame_until<T: serde::de::DeserializeOwned>(
    stream: &mut std::os::unix::net::UnixStream,
    deadline: std::time::Instant,
) -> io::Result<T> {
    with_nonblocking(stream, |stream| {
        let mut received_any = false;
        let mut magic = [0u8; 4];
        read_exact_until(stream, &mut magic, deadline, &mut received_any)?;
        read_frame_after_magic(stream, magic, deadline, &mut received_any)
    })
}

#[cfg(unix)]
pub(super) fn read_frame_timeout<T: serde::de::DeserializeOwned>(
    stream: &mut std::os::unix::net::UnixStream,
    idle_timeout: std::time::Duration,
    command_deadline: Option<std::time::Instant>,
) -> io::Result<Option<T>> {
    with_nonblocking(stream, |stream| {
        let mut received_any = false;
        let mut magic = [0u8; 4];
        let idle_deadline = std::time::Instant::now() + idle_timeout;
        if let Err(error) =
            read_exact_until(stream, &mut magic[..1], idle_deadline, &mut received_any)
        {
            if !received_any && error.kind() == io::ErrorKind::TimedOut {
                return Ok(None);
            }
            return Err(error);
        }

        // The short timeout above only answers whether a new frame has begun.
        // Once its first byte arrives, keep one absolute deadline for the rest
        // of the frame so a stalled or dripping peer cannot extend it forever.
        let frame_deadline = command_deadline.map_or_else(
            || std::time::Instant::now() + FRAME_IO_TIMEOUT,
            |deadline| (std::time::Instant::now() + FRAME_IO_TIMEOUT).min(deadline),
        );
        read_exact_until(stream, &mut magic[1..], frame_deadline, &mut received_any)?;
        read_frame_after_magic(stream, magic, frame_deadline, &mut received_any).map(Some)
    })
}

#[cfg(unix)]
fn read_frame_after_magic<T: serde::de::DeserializeOwned>(
    stream: &mut std::os::unix::net::UnixStream,
    magic: [u8; 4],
    deadline: std::time::Instant,
    received_any: &mut bool,
) -> io::Result<T> {
    if &magic != FRAME_MAGIC {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "inline helper frame has invalid version marker",
        ));
    }
    let mut length = [0u8; 4];
    read_exact_until(stream, &mut length, deadline, received_any)?;
    let length = u32::from_be_bytes(length) as usize;
    if length == 0 || length > MAX_FRAME_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "inline helper frame exceeds its size limit",
        ));
    }
    let mut payload = vec![0; length];
    read_exact_until(stream, &mut payload, deadline, received_any)?;
    serde_json::from_slice(&payload).map_err(io::Error::other)
}
