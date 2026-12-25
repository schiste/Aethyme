//! Object hashes and file identities of orphan residue.

use super::*;

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl OrphanBlobHasher {
    pub(super) fn new(object_id_len: usize, size: u64) -> Result<Self, String> {
        let header = format!("blob {size}\0");
        match object_id_len {
            40 => {
                let mut hasher = sha1::Sha1::new();
                hasher.update(header.as_bytes());
                Ok(Self::Sha1(hasher))
            }
            64 => {
                let mut hasher = sha2::Sha256::new();
                hasher.update(header.as_bytes());
                Ok(Self::Sha256(hasher))
            }
            _ => Err("the pinned commit has an unsupported object ID format".into()),
        }
    }

    pub(super) fn update(&mut self, bytes: &[u8]) {
        match self {
            Self::Sha1(hasher) => hasher.update(bytes),
            Self::Sha256(hasher) => hasher.update(bytes),
        }
    }

    pub(super) fn finish(self) -> String {
        match self {
            Self::Sha1(hasher) => format!("{:x}", hasher.finalize()),
            Self::Sha256(hasher) => format!("{:x}", hasher.finalize()),
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn unix_file_identity(metadata: &std::fs::Metadata) -> (u64, u64) {
    (metadata.dev(), metadata.ino())
}
