//! Snapshot pages and acknowledgements.

use super::*;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotPage {
    pub snapshot: SnapshotDescriptor,
    pub offset: u32,
    pub items: Vec<Event>,
    pub next_offset: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MetadataAck {
    pub stream: StreamWitness,
    pub message: String,
}

impl SnapshotPage {
    /// Check page consistency against explicit data expectations. A separate
    /// native lease is still required for authorization and completeness trust.
    pub fn validate_for(
        &self,
        current: &StreamWitness,
        pinned: Option<&SnapshotDescriptor>,
        offset: u32,
    ) -> Result<(), ExchangeError> {
        current.validate()?;
        self.snapshot.validate()?;
        if &self.snapshot.stream != current || pinned.is_some_and(|s| s != &self.snapshot) {
            return Err(ExchangeError::Stale);
        }
        if self.offset != offset || self.items.len() > MAX_BATCH_ITEMS {
            return Err(ExchangeError::Limit);
        }
        let end = self
            .offset
            .checked_add(u32::try_from(self.items.len()).map_err(|_| ExchangeError::Limit)?)
            .ok_or(ExchangeError::Limit)?;
        if end > self.snapshot.item_count {
            return Err(ExchangeError::Incomplete);
        }
        match self.next_offset {
            Some(next)
                if next == end && end < self.snapshot.item_count && !self.items.is_empty() => {}
            None if end == self.snapshot.item_count => {}
            _ => return Err(ExchangeError::Incomplete),
        }
        let mut positions = BTreeSet::new();
        let mut records = BTreeSet::new();
        let mut total_bytes = 0usize;
        for event in &self.items {
            if event.stream != self.snapshot.stream || event.sequence > self.snapshot.watermark {
                return Err(ExchangeError::Stale);
            }
            let encoded = event.record()?;
            total_bytes = total_bytes
                .checked_add(encoded.canonical_bytes().len())
                .ok_or(ExchangeError::Limit)?;
            if total_bytes > MAX_SNAPSHOT_PAGE_BYTES {
                return Err(ExchangeError::Limit);
            }
            if !positions.insert(event.sequence) || !records.insert(event.packet.record()?.id()) {
                return Err(invalid("duplicate snapshot item"));
            }
        }
        Ok(())
    }
}

impl MetadataAck {
    /// A subject check is not source retention, adoption or a native lease.
    pub fn validate_for(
        &self,
        current: &StreamWitness,
        message: &RecordId,
    ) -> Result<(), ExchangeError> {
        self.stream.validate()?;
        current.validate()?;
        record_id(&self.message)?;
        if &self.stream != current {
            return Err(ExchangeError::Stale);
        }
        if self.message != message.as_str() {
            return Err(invalid("acknowledgment subject"));
        }
        Ok(())
    }
}
