//! Bounded reads a replay needs.

use super::*;

/// RFC 4648 base32, lowercase, unpadded.
pub(crate) fn base32_lower(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";
    let mut out = String::new();
    let mut buffer = 0_u32;
    let mut bits = 0;
    for byte in bytes {
        buffer = (buffer << 8) | u32::from(*byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(ALPHABET[((buffer >> bits) & 31) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(ALPHABET[((buffer << (5 - bits)) & 31) as usize] as char);
    }
    out
}

pub(super) fn read_replay_object(
    store: &CollaborationStore,
    digest: &ObjectDigest,
    per_object_limit: usize,
    remaining: &mut usize,
) -> Result<Vec<u8>, IdentityStoreError> {
    let path = archive::object_path(store, digest);
    let metadata = match std::fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.file_type().is_file() => metadata,
        Ok(_) => {
            return Err(IdentityStoreError::Archive(archive::ArchiveError::Io {
                path,
                source: std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "identity replay object is not a regular file",
                ),
            }));
        }
        Err(source) => {
            return Err(IdentityStoreError::Archive(archive::ArchiveError::Io {
                path,
                source,
            }));
        }
    };
    if metadata.len() > per_object_limit as u64 {
        return Err(IdentityStoreError::Archive(archive::ArchiveError::Io {
            path,
            source: std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "identity replay object exceeds its per-object bound",
            ),
        }));
    }
    if metadata.len() > *remaining as u64 {
        return Err(IdentityStoreError::ReplayByteLimit);
    }
    let bytes = archive::read_object_bounded(store, digest, per_object_limit.min(*remaining))?;
    *remaining -= bytes.len();
    Ok(bytes)
}

pub(super) fn acquire_archive_use(
    store: &CollaborationStore,
) -> Result<ArchiveUse, IdentityStoreError> {
    collaboration_gc::archive_use(store).map_err(|source| IdentityStoreError::ArchiveLock {
        path: collaboration_gc::lock_path(store),
        source,
    })
}

pub(super) fn validate_archive_use(
    store: &CollaborationStore,
    archive_use: &ArchiveUse,
) -> Result<(), IdentityStoreError> {
    if archive_use.covers(store) {
        Ok(())
    } else {
        Err(IdentityStoreError::ForeignArchiveUse)
    }
}
