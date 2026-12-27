//! Canonical serialization within a size limit.

use super::*;

#[derive(Serialize)]
struct RecordEnvelope<'a, T> {
    pub(super) schema: &'static str,
    pub(super) spec: &'a T,
}

struct LimitedWriter {
    pub(super) bytes: usize,
    pub(super) limit: usize,
    pub(super) exceeded: bool,
}

impl Write for LimitedWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let Some(total) = self.bytes.checked_add(bytes.len()) else {
            self.exceeded = true;
            return Err(io::Error::new(
                io::ErrorKind::WriteZero,
                "record size limit",
            ));
        };
        if total > self.limit {
            self.exceeded = true;
            return Err(io::Error::new(
                io::ErrorKind::WriteZero,
                "record size limit",
            ));
        }
        self.bytes = total;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(super) fn canonical(
    schema: &'static RecordSchema,
    spec: &impl Serialize,
) -> Result<Record, ExchangeError> {
    canonical_with_limit(schema, spec, MAX_PACKET_BYTES)
}

pub(super) fn canonical_with_limit(
    schema: &'static RecordSchema,
    spec: &impl Serialize,
    max_bytes: usize,
) -> Result<Record, ExchangeError> {
    let envelope = RecordEnvelope {
        schema: schema.name,
        spec,
    };
    let limit = max_bytes.min(MAX_REVISION_PACKET_BYTES);
    let mut counter = LimitedWriter {
        bytes: 0,
        limit,
        exceeded: false,
    };
    if let Err(error) = serde_json::to_writer(&mut counter, &envelope) {
        if counter.exceeded {
            return Err(ExchangeError::Limit);
        }
        return Err(error.into());
    }
    let encoded_len = counter.bytes;
    let mut bytes = Vec::with_capacity(encoded_len);
    serde_json::to_writer(&mut bytes, &envelope)?;
    if bytes.len() != encoded_len {
        return Err(invalid("record size changed after preflight"));
    }
    let record = Record::decode(&bytes, &[schema])?;
    if record.canonical_bytes().len() != encoded_len {
        return Err(invalid("canonical record size differs from preflight"));
    }
    Ok(record)
}
