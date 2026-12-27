//! A bounded payload carried as hex.

use super::*;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub(super) enum HexPayloadWire {
    Inline(String),
    Chunks(Vec<String>),
}

/// Canonical bounded lowercase-hex bytes for the experimental revision packet.
/// Values up to the generic string cap remain a string for legacy compatibility;
/// larger values use normalized 64 KiB hex chunks in the same field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct BoundedHexPayload(pub(super) HexPayloadWire);

impl BoundedHexPayload {
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, ExchangeError> {
        if bytes.is_empty() {
            return Err(invalid("empty revision byte payload"));
        }
        if bytes.len() > MAX_REVISION_OBJECT_BYTES_IN_PACKET {
            return Err(ExchangeError::Limit);
        }
        if bytes.len() <= MAX_REVISION_HEX_CHUNK_BYTES {
            return Ok(Self(HexPayloadWire::Inline(lower_hex(bytes))));
        }

        let chunks = bytes
            .chunks(MAX_REVISION_HEX_CHUNK_BYTES)
            .map(lower_hex)
            .collect::<Vec<_>>();
        if chunks.len() > MAX_REVISION_HEX_CHUNKS {
            return Err(ExchangeError::Limit);
        }
        Ok(Self(HexPayloadWire::Chunks(chunks)))
    }

    pub(super) fn encoded_hex_len(&self) -> Result<usize, ExchangeError> {
        match &self.0 {
            HexPayloadWire::Inline(value) => {
                validate_hex_chunk(value)?;
                Ok(value.len())
            }
            HexPayloadWire::Chunks(chunks) => {
                if chunks.is_empty() {
                    return Err(invalid("empty revision hex chunks"));
                }
                if chunks.len() > MAX_REVISION_HEX_CHUNKS {
                    return Err(ExchangeError::Limit);
                }
                let mut total = 0usize;
                for (index, chunk) in chunks.iter().enumerate() {
                    validate_hex_chunk(chunk)?;
                    if index + 1 < chunks.len() && chunk.len() != MAX_REVISION_HEX_CHUNK_CHARS {
                        return Err(invalid("noncanonical revision hex chunks"));
                    }
                    total = total.checked_add(chunk.len()).ok_or(ExchangeError::Limit)?;
                }
                if total <= MAX_REVISION_HEX_CHUNK_CHARS {
                    return Err(invalid("noncanonical revision hex chunks"));
                }
                if total > MAX_REVISION_PACKET_BYTES {
                    return Err(ExchangeError::Limit);
                }
                Ok(total)
            }
        }
    }

    pub fn decode(&self, max_bytes: usize) -> Result<Vec<u8>, ExchangeError> {
        let encoded_len = self.encoded_hex_len()?;
        let decoded_len = encoded_len / 2;
        if decoded_len > max_bytes || decoded_len > MAX_REVISION_OBJECT_BYTES_IN_PACKET {
            return Err(ExchangeError::Limit);
        }
        let mut decoded = Vec::with_capacity(decoded_len);
        match &self.0 {
            HexPayloadWire::Inline(value) => {
                decoded.extend(decode_lower_hex(value, max_bytes)?);
            }
            HexPayloadWire::Chunks(chunks) => {
                for chunk in chunks {
                    decoded.extend(decode_lower_hex(chunk, max_bytes - decoded.len())?);
                }
            }
        }
        Ok(decoded)
    }
}

pub(super) fn validate_hex_chunk(value: &str) -> Result<(), ExchangeError> {
    if value.len() > MAX_REVISION_HEX_CHUNK_CHARS {
        return Err(ExchangeError::Limit);
    }
    if value.is_empty()
        || !value.len().is_multiple_of(2)
        || value.bytes().any(|byte| hex_digit(byte).is_none())
    {
        return Err(invalid("lowercase hex payload chunk"));
    }
    Ok(())
}
