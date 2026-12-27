//! Overlay fragments: typed, non-per-file producer outputs.
//!
//! Per-file [`Fragment`](crate::Fragment)s cover what the parser
//! finds *inside one source file*. Some indexer passes don't fit
//! that shape — they synthesize repo-level structure, harvest
//! config values across many files, classify risk areas from
//! heuristics, etc. Those producers used to live in the engine's
//! `passes/` directory and write to redb tables; Phase 4.7
//! (variant C1) collapses them into the fragment-store layer so
//! the engine has exactly one persistence target.
//!
//! An `OverlayFragment<P>` is the on-disk unit of that absorption:
//! one file per overlay kind under `<repo>/.aethyme/graph/
//! _overlays/<kind>.bin`, sibling of the per-module `_index/`
//! shards.
//!
//! ## Why generic over `P`
//!
//! Each overlay kind has its own payload type defined in the
//! indexer crate (Phase 4.7.3+: `StructureOverlay`, `ConfigsOverlay`,
//! `DocsOverlay`, `RisksOverlay`, …). Encoding each into its own
//! bincode-discriminant space — rather than under one giant
//! `Overlay` enum — means adding a new producer never disturbs
//! existing overlays' bytes. Tradeoff: callers must know which
//! `P` to decode. That's a non-issue because the caller asked for
//! a specific kind (they typed `read_overlay::<RisksOverlay>(…)`).
//!
//! ## Determinism contract
//!
//! The wrapper guarantees deterministic bytes *given a deterministic
//! payload*. Producers are responsible for canonicalizing their
//! payload — usually by sorting collections before constructing the
//! overlay. Per-kind payload types should document and test their
//! own ordering discipline the same way [`Fragment::new`](crate::Fragment::new) sorts
//! nodes and edges.
//!
//! ## Versioning
//!
//! Two independent version fields:
//!
//! - `schema_version` — the wire format. Forever 1 per schema-doc
//!   §5.4 (any bump is a forever-format-change incident).
//! - `producer_version` — a free-form string identifying the
//!   producer's *logic* version. Lets the indexer detect "the
//!   bytes parse fine, but the meaning has drifted" separately
//!   from "the bytes won't parse." Use case: bumping the area-
//!   inference heuristic without changing the payload struct.

use serde::{Deserialize, Serialize};

use crate::layout::validate_module_name;

mod accessors;
mod bytes;
mod errors;
pub use bytes::{read_overlay_bytes, write_overlay_bytes};
pub use errors::{OverlayBuildError, OverlayDecodeError, OverlayEncodeError};

/// A typed overlay payload written to `_overlays/<kind>.bin`.
///
/// Fields are public for read access. Construction goes through
/// [`OverlayFragment::new`] which records the current
/// [`SCHEMA_VERSION`](Self::SCHEMA_VERSION) and stamps the supplied
/// `kind` and `producer_version`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverlayFragment<P> {
    /// The overlay kind (e.g. `"structure"`, `"configs"`,
    /// `"docs"`, `"risks"`, `"areas"`). Duplicated from the
    /// filename for provenance verification at decode time —
    /// same discipline as [`Fragment::file_path`](crate::Fragment::file_path).
    kind: Box<str>,
    /// Wire-format version. Currently 1. A bump requires the
    /// forever-format-change ceremony described in graph-schema
    /// §5.4.
    schema_version: u32,
    /// Free-form producer-logic version. Bumped by the producer
    /// when its *interpretation* of inputs changes, independent
    /// of the payload struct's wire format. The storage layer
    /// records this verbatim. Readers must supply the expected version
    /// and refuse an overlay produced by different logic before exposing
    /// its payload; callers can then rerun the producer.
    producer_version: Box<str>,
    /// The kind-specific payload.
    payload: P,
}

impl<P> OverlayFragment<P> {
    /// Current wire-format version. Per the "no schema versioning"
    /// rule in graph-schema §5.4, this is forever 1.
    pub const SCHEMA_VERSION: u32 = 1;

    /// Construct an OverlayFragment. Validates `kind` against
    /// [`validate_module_name`] (overlay kinds share the same
    /// path-safety rules as module names — no separators, no NUL,
    /// no `.`/`..`).
    pub fn new(kind: &str, producer_version: &str, payload: P) -> Result<Self, OverlayBuildError> {
        validate_module_name(kind).map_err(OverlayBuildError::Kind)?;
        if producer_version.is_empty() {
            return Err(OverlayBuildError::EmptyProducerVersion);
        }
        Ok(Self {
            kind: kind.into(),
            schema_version: Self::SCHEMA_VERSION,
            producer_version: producer_version.into(),
            payload,
        })
    }
}
