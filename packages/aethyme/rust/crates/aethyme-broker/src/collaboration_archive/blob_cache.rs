//! A persistent map from Git blob ID to content digest, so a capture does not
//! read and hash again a blob an earlier capture already verified.
//!
//! A Git object ID names its bytes, so the SHA-256 of a blob never changes
//! while its ID does not. A row is written only after a capture read the
//! source, checked it against its Git ID and published (or found) the
//! content object. A later capture trusts a row only while that object is
//! still present and intact (its bytes are hashed, and its age refreshed so
//! reclamation's grace period sees the use); a missing object (reclaimed)
//! drops the row and takes the normal read path, a damaged one is an error as
//! on the read path. The cache never decides a digest the
//! read path would not have: it only skips re-deriving one.
//!
//! Spans: `collaboration_archive_blob_cache_lookup` (one per capture) and
//! inside it `collaboration_archive_blob_cache_verify` (hashing the objects),
//! `collaboration_archive_blob_cache_write` (one per capture that
//! learned blobs); counters `collaboration_archive_blob_cached` (hits) and
//! `collaboration_archive_blob_cache_stale` (rows dropped).

use super::{
    ArchiveError, CollaborationStore, ObjectDigest, ObjectFormat, hash_file, object_path,
    parse_digest, touch,
};
use rusqlite::params;
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::time::Duration;

mod lookup;
mod remember;

pub(super) use lookup::lookup;
pub(super) use remember::remember;

/// Content objects each worker must have before another worker is worth it.
const OBJECTS_PER_WORKER: usize = 64;

/// Most workers one capture uses, so that it leaves the machine usable.
const MAX_WORKERS: usize = 4;

/// Blobs whose content digest and size are known, by Git ID.
pub(super) type KnownBlobs = HashMap<String, ([u8; 32], u64)>;

/// One cache row whose content object has still to be checked.
struct Row {
    oid: String,
    digest: ObjectDigest,
    size: u64,
    path: PathBuf,
}
