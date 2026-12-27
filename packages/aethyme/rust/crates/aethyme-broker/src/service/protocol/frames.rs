//! Reading and writing bounded protocol frames.

use super::*;

/// Read at most one bounded frame. EOF without a newline is an incomplete
/// message, even when the prefix happens to be valid JSON. Callers must set
/// socket deadlines separately: a byte bound is not a time bound.
pub fn read_frame<T: serde::de::DeserializeOwned>(reader: &mut impl BufRead) -> io::Result<T> {
    serde_json::from_slice(&read_frame_bytes(reader)?).map_err(|error| invalid(error.to_string()))
}

pub(crate) fn read_frame_bytes(reader: &mut impl BufRead) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "incomplete broker service frame",
            ));
        }
        let count = available
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(available.len(), |position| position + 1);
        if count > MAX_FRAME_BYTES - bytes.len() {
            return Err(invalid("broker service frame exceeds byte limit"));
        }
        let complete = available[count - 1] == b'\n';
        bytes.extend_from_slice(&available[..count]);
        reader.consume(count);
        if complete {
            return Ok(bytes);
        }
    }
}

/// Serialize and check the complete frame before writing any bytes.
pub fn write_frame<T: Serialize>(writer: &mut impl Write, value: &T) -> io::Result<()> {
    let bytes = serde_json::to_vec(value).map_err(|error| invalid(error.to_string()))?;
    if bytes.len() >= MAX_FRAME_BYTES {
        return Err(invalid("broker service frame exceeds byte limit"));
    }
    writer.write_all(&bytes)?;
    writer.write_all(b"\n")?;
    writer.flush()
}
