//! Decoding a response.

use super::*;

/// Decode the canonical internal response format under an explicit caller
/// limit. The attempt-bound JSON envelope should be preferred for CLI import.
pub fn decode_response_bytes(bytes: &[u8], max_bytes: u64) -> Result<Response, ResolutionError> {
    let max_bytes =
        usize::try_from(max_bytes).map_err(|_| invalid("asynchronous response byte limit"))?;
    if max_bytes == 0 || max_bytes > MAX_ASYNC_RESPONSE_BYTES || bytes.len() > max_bytes {
        return Err(invalid("asynchronous response byte limit"));
    }
    decode_response(bytes)
}

pub(super) struct ResponseReader<'a> {
    pub(super) bytes: &'a [u8],
    pub(super) offset: usize,
}

impl ResponseReader<'_> {
    pub(super) fn take(&mut self, length: usize) -> Result<&[u8], ResolutionError> {
        let end = self
            .offset
            .checked_add(length)
            .ok_or_else(|| invalid("response length overflow"))?;
        if end > self.bytes.len() {
            return Err(invalid("truncated asynchronous response"));
        }
        let slice = &self.bytes[self.offset..end];
        self.offset = end;
        Ok(slice)
    }

    pub(super) fn byte(&mut self) -> Result<u8, ResolutionError> {
        Ok(self.take(1)?[0])
    }
}

pub(super) fn decode_response(bytes: &[u8]) -> Result<Response, ResolutionError> {
    if bytes.len() > MAX_ASYNC_RESPONSE_BYTES || !bytes.starts_with(ASYNC_RESPONSE_MAGIC) {
        return Err(invalid("unsupported asynchronous response encoding"));
    }
    let mut reader = ResponseReader {
        bytes,
        offset: ASYNC_RESPONSE_MAGIC.len(),
    };
    let response = match reader.byte()? {
        0 => Response::Unresolved(reader.string()?),
        1 => Response::Inconclusive(reader.string()?),
        2 => {
            let brief = match reader.byte()? {
                0 => None,
                1 => Some(reader.string()?),
                _ => return Err(invalid("malformed response brief marker")),
            };
            let count = reader.u32()? as usize;
            if count > 4096 {
                return Err(invalid("too many response paths"));
            }
            let mut writes = BTreeMap::new();
            for _ in 0..count {
                let path = reader.string()?;
                let file = match reader.byte()? {
                    0 => None,
                    1 => {
                        let kind = match reader.byte()? {
                            0 => EntryKind::Regular,
                            1 => EntryKind::Executable,
                            2 => EntryKind::Symlink,
                            _ => return Err(invalid("malformed response entry kind")),
                        };
                        Some(ProposedFile {
                            kind,
                            bytes: reader.bytes()?,
                        })
                    }
                    _ => return Err(invalid("malformed response file marker")),
                };
                if writes.insert(path, file).is_some() {
                    return Err(invalid("duplicate response path"));
                }
            }
            Response::Proposal(Proposal { writes, brief })
        }
        _ => return Err(invalid("malformed asynchronous response kind")),
    };
    if reader.offset != bytes.len() {
        return Err(invalid("trailing bytes in asynchronous response"));
    }
    Ok(response)
}
