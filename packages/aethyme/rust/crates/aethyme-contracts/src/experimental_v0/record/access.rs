//! A decoded record's members, bytes and identity.

use super::*;

impl Record {
    pub fn schema(&self) -> &'static str {
        self.schema.name
    }

    pub fn get(&self, field: &str) -> Option<&Value> {
        self.object.get(field)
    }

    /// The bytes the ID hashes, after the domain header.
    pub fn canonical_bytes(&self) -> Vec<u8> {
        Value::Object(self.object.clone()).to_canonical_bytes()
    }

    pub fn id(&self) -> RecordId {
        let mut preimage = RECORD_DOMAIN.to_vec();
        preimage.extend_from_slice(&self.canonical_bytes());
        RecordId(digest::encode(&preimage))
    }
}
