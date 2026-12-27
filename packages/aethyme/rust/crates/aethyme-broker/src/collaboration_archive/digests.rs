//! Forms of an object digest.

use super::*;

impl ObjectDigest {
    /// The digest a `SourceSnapshotId` names: its manifest object.
    pub fn of_snapshot(id: &SourceSnapshotId) -> Self {
        let hex = &id.as_str()["sha256:".len()..];
        let mut bytes = [0; 32];
        for (i, byte) in bytes.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).expect("canonical id");
        }
        Self(bytes)
    }

    pub fn raw(&self) -> [u8; 32] {
        self.0
    }

    pub fn hex(&self) -> String {
        self.0.iter().map(|b| format!("{b:02x}")).collect()
    }
}
