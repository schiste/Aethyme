//! Serializing a bounded frame payload.

use super::*;

#[cfg(unix)]
pub(super) fn serialize_frame_payload<T: serde::Serialize>(value: &T) -> io::Result<Vec<u8>> {
    let mut payload = BoundedPayload {
        bytes: Vec::with_capacity(8 * 1024),
        limit: MAX_FRAME_BYTES,
    };
    serde_json::to_writer(&mut payload, value).map_err(io::Error::other)?;
    if payload.bytes.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "inline helper frame is outside its size limit",
        ));
    }
    Ok(payload.bytes)
}

#[cfg(unix)]
pub(super) fn frame_length(payload: &[u8]) -> io::Result<u32> {
    u32::try_from(payload.len()).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "inline helper frame length does not fit its header",
        )
    })
}

#[cfg(unix)]
pub(super) struct BoundedPayload {
    pub(in super::super) bytes: Vec<u8>,
    pub(in super::super) limit: usize,
}

#[cfg(unix)]
impl io::Write for BoundedPayload {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let Some(next_length) = self.bytes.len().checked_add(bytes.len()) else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "inline helper frame length overflowed",
            ));
        };
        if next_length > self.limit {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "inline helper frame exceeds its size limit",
            ));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
