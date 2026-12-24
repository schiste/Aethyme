//! Experimental Local peer metadata exchange (#676). Serialized packets are
//! advisory data. Only an operator-appointed native adapter can supply current
//! authorization; no packet grants retention, verification or adoption.

use aethyme_contracts::experimental_v0::{
    ContributionId, ContributionRevision, FieldKind, FieldSpec, ProjectId, Record, RecordId,
    RecordSchema, SourceSnapshotId, brief::Brief,
};
pub use manager::{
    AppointedPeer, Delivery, appoint, deliver, disable, enqueue, poll, projection,
    recover_snapshot, stage_capture_metadata,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    io::{self, Write},
};

mod canonical_json;
mod digests;
mod hex_payload;
mod ids;
mod manager;
mod metadata;
mod metadata_revision;
mod pages;
mod peer;
#[cfg(test)]
mod revision_tests;
mod scope;
mod stream;
#[cfg(test)]
mod tests;

use canonical_json::canonical;
use canonical_json::canonical_with_limit;
use digests::decode_lower_hex;
use digests::digest_text;
use digests::hex_digit;
use digests::lower_hex;
pub use hex_payload::BoundedHexPayload;
#[cfg(test)]
use hex_payload::HexPayloadWire;
use hex_payload::validate_hex_chunk;
use ids::invalid;
use ids::record_id;
use ids::source_id;
use ids::token;
pub use metadata::Metadata;
pub use pages::MetadataAck;
pub use pages::SnapshotPage;
pub use peer::PeerSpec;
pub use peer::SourceAvailability;
pub use scope::Scope;
use scope::paths;
use scope::revision_paths;
pub use stream::Cursor;
pub use stream::Event;
pub use stream::SnapshotDescriptor;
pub use stream::StreamWitness;

pub const PROFILE: &str = "aethyme.exchange.scoped-metadata/provisional-v0";

pub const MAX_PACKET_BYTES: usize = 16 * 1024;

/// Revision packets use the same total-document cap as every generic Record.
/// Both the packet and enclosing event are measured before serialization, so
/// the full event envelope must fit this limit too.
pub const MAX_REVISION_PACKET_BYTES: usize =
    aethyme_contracts::experimental_v0::canonical_json::MAX_DOCUMENT_BYTES;

const MAX_REVISION_OBJECT_BYTES_IN_PACKET: usize = MAX_REVISION_PACKET_BYTES / 2;

const MAX_REVISION_HEX_CHUNK_CHARS: usize =
    aethyme_contracts::experimental_v0::canonical_json::MAX_STRING_BYTES;

const MAX_REVISION_HEX_CHUNK_BYTES: usize = MAX_REVISION_HEX_CHUNK_CHARS / 2;

const MAX_REVISION_HEX_CHUNKS: usize = MAX_REVISION_PACKET_BYTES / MAX_REVISION_HEX_CHUNK_CHARS;

pub const MAX_SNAPSHOT_PAGE_BYTES: usize = 32 * 1024 * 1024;

/// Bound the complete in-memory snapshot assembled from multiple pages.
pub const MAX_SNAPSHOT_RECOVERY_BYTES: usize = 64 * 1024 * 1024;

pub const MAX_BATCH_ITEMS: usize = 64;

pub const MAX_VISIBLE_ITEMS: usize = 1024;

pub const MAX_BUFFERED_EVENTS: usize = 256;

pub const MAX_STREAM_POSITION: u64 = (1u64 << 53) - 1;

pub const DATA_ROLE: &str = "untrusted_advisory_metadata";

static PACKET: RecordSchema = RecordSchema {
    name: "aethyme.exchange-packet/provisional-v0",
    fields: &[FieldSpec {
        name: "spec",
        required: true,
        kind: FieldKind::Opaque,
        capability: None,
    }],
    capabilities: &[],
};

static EVENT: RecordSchema = RecordSchema {
    name: "aethyme.exchange-event/provisional-v0",
    fields: &[FieldSpec {
        name: "spec",
        required: true,
        kind: FieldKind::Opaque,
        capability: None,
    }],
    capabilities: &[],
};

#[derive(Debug, thiserror::Error)]
pub enum ExchangeError {
    #[error("invalid exchange metadata: {0}")]
    Invalid(String),
    #[error("peer access is revoked or forbidden")]
    Forbidden,
    #[error("peer authorization or stream is stale")]
    Stale,
    #[error("peer is offline; remote cached access is unavailable")]
    Offline,
    #[error("peer authorization expired")]
    Expired,
    #[error("exchange limit exceeded")]
    Limit,
    #[error("peer response is incomplete")]
    Incomplete,
    #[error("peer adapter profile is unsupported")]
    Unsupported,
    #[error("native peer adapter failed: {0}")]
    Native(String),
    #[error(transparent)]
    Record(#[from] aethyme_contracts::experimental_v0::RecordError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Archive(#[from] crate::collaboration_archive::ArchiveError),
    #[error(transparent)]
    Authority(#[from] crate::local_authority::AuthorityError),
    #[error(transparent)]
    Capture(#[from] crate::collaboration_capture::CaptureError),
}

/// A trusted native adapter supplies and owns this lease. A deserialized event,
/// receipt, JWT-looking string or cached cursor is never an implementation of it.
/// Revocation/freshness checks and the deadline must use the adapter's real
/// authority. The lease stays held through the consumer's local commit.
/// Implementations are appointed operator code, not repository workloads.
pub trait NativeAuthorizationLease {
    fn stream(&self) -> &StreamWitness;
    fn valid_until_ms(&self) -> i64;
    fn check_current(&self) -> Result<(), ExchangeError>;
    fn visible(&self, packet: &Metadata) -> bool;
}

/// Transport boundary for an explicitly appointed native adapter. This package
/// qualifies controlled peers first; no HTTP/server authentication is inferred
/// from implementing this trait, and no default remote adapter is installed.
pub trait TrustedPeer {
    fn profile(&self) -> &str;
    fn service_id(&self) -> &str;
    fn authorize(
        &self,
        binding: &PeerSpec,
        binding_id: &RecordId,
    ) -> Result<Box<dyn NativeAuthorizationLease + '_>, ExchangeError>;
    fn send(
        &self,
        lease: &dyn NativeAuthorizationLease,
        message: &Record,
    ) -> Result<MetadataAck, ExchangeError>;
    fn events(
        &self,
        lease: &dyn NativeAuthorizationLease,
        cursor: &Cursor,
    ) -> Result<Vec<Event>, ExchangeError>;
    fn snapshot(
        &self,
        lease: &dyn NativeAuthorizationLease,
        pinned: Option<&SnapshotDescriptor>,
        offset: u32,
    ) -> Result<SnapshotPage, ExchangeError>;
}
