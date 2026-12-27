//! Connecting and exchanging messages.

use super::*;

pub(super) fn connect(directory: &Path) -> io::Result<UnixStream> {
    private_directory(directory)?;
    let socket = directory.join("broker-service.sock");
    let metadata = fs::symlink_metadata(&socket)?;
    if !metadata.file_type().is_socket()
        || metadata.uid() != owner()
        || metadata.mode() & 0o077 != 0
    {
        return Err(refusal("unsafe service socket"));
    }
    let stream = UnixStream::connect(&socket)?;
    Ok(stream)
}

// Resetting SO_RCVTIMEO after each successful byte would allow a trickling
// client to retain a worker indefinitely. Bound the entire frame instead.
pub(super) fn write_message<T: serde::Serialize>(
    stream: &mut UnixStream,
    value: &T,
) -> io::Result<()> {
    protocol::write_frame(
        &mut super::super::socket_io::DeadlineIo::new(stream, IO_TIMEOUT)?,
        value,
    )
}

pub(super) fn read_message<T: serde::de::DeserializeOwned>(
    stream: &mut UnixStream,
) -> io::Result<T> {
    serde_json::from_slice(&read_bytes(stream)?)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

pub(super) fn read_bytes(stream: &mut UnixStream) -> io::Result<Vec<u8>> {
    protocol::read_frame_bytes(&mut BufReader::new(
        super::super::socket_io::DeadlineIo::new(stream, IO_TIMEOUT)?,
    ))
}
