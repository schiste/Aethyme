//! Bounded JSON headers.

use super::*;

/// Serialize a broker-owned header value without constructing an unbounded
/// intermediate string. The JSON writer keeps only the bounded prefix; the
/// normal log header writer will add its truncation marker if needed.
pub(crate) fn bounded_json<T: serde::Serialize>(value: &T) -> io::Result<(Vec<u8>, bool)> {
    let mut writer = CappedHeaderBuffer {
        bytes: Vec::with_capacity(MAX_HEADER_BYTES),
        truncated: false,
    };
    serde_json::to_writer(&mut writer, value).map_err(io::Error::other)?;
    Ok((writer.bytes, writer.truncated))
}

pub(super) struct CappedHeaderBuffer {
    pub(in super::super) bytes: Vec<u8>,
    pub(in super::super) truncated: bool,
}

impl Write for CappedHeaderBuffer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let room = MAX_HEADER_BYTES.saturating_sub(self.bytes.len());
        let keep = bytes.len().min(room);
        self.bytes.extend_from_slice(&bytes[..keep]);
        self.truncated |= keep < bytes.len();
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
