//! Stream positions, events and snapshot descriptors.

use super::*;

/// A transport witness is serialized history. It must match a separate currently
/// held native authorization lease before using any event, cursor or snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StreamWitness {
    pub binding: String,
    pub reader: String,
    pub scope_digest: String,
    pub visibility_generation: String,
    pub incarnation: String,
    pub remote_authority_epoch: String,
}

impl StreamWitness {
    pub fn validate(&self) -> Result<(), ExchangeError> {
        record_id(&self.binding)?;
        record_id(&self.scope_digest)?;
        if [
            &self.reader,
            &self.visibility_generation,
            &self.incarnation,
            &self.remote_authority_epoch,
        ]
        .iter()
        .any(|s| !token(s))
        {
            return Err(invalid("stream witness"));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cursor {
    pub stream: StreamWitness,
    pub position: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Event {
    pub stream: StreamWitness,
    pub sequence: u64,
    pub packet: Metadata,
}

impl Event {
    pub fn record(&self) -> Result<Record, ExchangeError> {
        self.stream.validate()?;
        self.packet.validate()?;
        if self.sequence == 0 || self.sequence > MAX_STREAM_POSITION {
            return Err(invalid("event position"));
        }
        let max_bytes = match &self.packet {
            Metadata::RevisionContribution { .. } => MAX_REVISION_PACKET_BYTES,
            Metadata::Contribution { .. } | Metadata::GenerationOffer { .. } => MAX_PACKET_BYTES,
        };
        canonical_with_limit(&EVENT, self, max_bytes)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotDescriptor {
    pub stream: StreamWitness,
    pub identity: String,
    pub item_count: u32,
    pub watermark: u64,
}

impl Cursor {
    /// Validate historical data only; this does not grant current peer access.
    pub fn validate(&self) -> Result<(), ExchangeError> {
        self.stream.validate()?;
        if self.position > MAX_STREAM_POSITION {
            return Err(invalid("cursor position"));
        }
        Ok(())
    }
}

impl SnapshotDescriptor {
    pub fn validate(&self) -> Result<(), ExchangeError> {
        self.stream.validate()?;
        record_id(&self.identity)?;
        if self.item_count as usize > MAX_VISIBLE_ITEMS || self.watermark > MAX_STREAM_POSITION {
            return Err(ExchangeError::Limit);
        }
        Ok(())
    }
}
