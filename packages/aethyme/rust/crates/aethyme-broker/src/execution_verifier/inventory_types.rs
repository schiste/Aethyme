//! The assertion inventory and its encodings.

use super::*;

#[derive(Debug, Clone)]
pub struct AssertionInventory {
    pub(super) record: Record,
    pub(super) cases: Vec<AssertionCase>,
}

impl PartialEq for AssertionInventory {
    fn eq(&self, other: &Self) -> bool {
        self.record.id() == other.record.id() && self.cases == other.cases
    }
}

impl Eq for AssertionInventory {}

pub(super) fn decode_record(
    bytes: &[u8],
    schema: &'static RecordSchema,
) -> Result<Record, VerificationError> {
    Record::decode(bytes, &[schema]).map_err(|e| VerificationError::Inventory(e.to_string()))
}

pub(super) fn digest(value: &str) -> Result<ObjectDigest, VerificationError> {
    let hex = value
        .strip_prefix("sha256:")
        .ok_or(VerificationError::Mismatch)?;
    let id = aethyme_contracts::experimental_v0::SourceSnapshotId::parse(&format!("sha256:{hex}"))
        .map_err(|_| VerificationError::Mismatch)?;
    Ok(ObjectDigest::of_snapshot(&id))
}

pub(super) fn hex_bytes(value: &str) -> Result<Vec<u8>, VerificationError> {
    if value.len() > 128 * 1024 || !value.len().is_multiple_of(2) {
        return Err(VerificationError::Inventory("stdin bounds".into()));
    }
    value
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            let n = |c: u8| match c {
                b'0'..=b'9' => Some(c - b'0'),
                b'a'..=b'f' => Some(c - b'a' + 10),
                _ => None,
            };
            Ok(
                (n(pair[0]).ok_or_else(|| VerificationError::Inventory("stdin hex".into()))? << 4)
                    | n(pair[1]).ok_or_else(|| VerificationError::Inventory("stdin hex".into()))?,
            )
        })
        .collect()
}
