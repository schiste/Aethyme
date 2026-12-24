//! Node identifiers (content-addressed via BLAKE3).
//!
//! A [`NodeId`] is a stable opaque handle for a node, formatted as
//! `<kind>:<repo>:<hash>`:
//!
//! - `<kind>` is the canonical snake_case name of the node's kind
//!   (see [`crate::NodeKind::name`]).
//! - `<repo>` is the repo's stable namespace identifier. Validated at
//!   construction to contain no `:` characters (otherwise the
//!   three-component format would be ambiguous to parse).
//! - `<hash>` is BLAKE3 truncated to 128 bits, base32-encoded
//!   (RFC 4648 alphabet, lowercase, no padding) — exactly 26 chars.
//!
//! ## What the ID survives
//!
//! Hash inputs are the **identifier tuple** `(repo, file_path,
//! symbol_name, kind_name)`. Body content is deliberately not in the
//! hash. This means:
//!
//! | Operation | ID survives? |
//! |---|---|
//! | Edit a function body (no name change) | ✅ |
//! | Edit an unrelated function in the same file | ✅ |
//! | Reformat whitespace | ✅ |
//! | Move a function to a different file | ❌ |
//! | Rename a function in place | ❌ |
//! | Change kind (refactor function → method) | ❌ |
//!
//! Rename tracking is intentionally NOT in scope (per the design
//! conversation's topic 2.2). Renames produce new IDs; consumers cope
//! via their own cross-rename heuristics if they need to.
//!
//! ## Determinism
//!
//! The hashing path is byte-deterministic. Three discipline choices
//! enforce this:
//!
//! 1. Inputs are length-prefixed (u64 little-endian length + bytes)
//!    so concatenation ambiguity cannot leak (`repo="foo"+path="bar"`
//!    vs `repo="foob"+path="ar"` produce different hashes).
//! 2. The order of the four inputs is fixed forever: repo, file_path,
//!    symbol_name, kind. Reordering would change every existing ID
//!    invisibly — exactly the forever-mistake "no schema versioning"
//!    forbids.
//! 3. The base32 alphabet is the standard RFC 4648 (lowercased), not
//!    Crockford or another variant. The schema doc previously
//!    specified Crockford; we settled on RFC 4648 lowercase because
//!    (a) `data-encoding` ships it as `BASE32_NOPAD` without a custom
//!    alphabet table, (b) the ambiguous-character benefit of
//!    Crockford (0/O, 1/I/l avoidance) is moot when the alphabet is
//!    case-normalized and we display IDs in monospace, and (c) RFC
//!    4648 is the more universally understood format.

use data_encoding::BASE32_NOPAD;
use serde::{Deserialize, Deserializer, Serialize};

use crate::NodeKind;

mod components;
mod errors;
mod hash;
mod parse;

pub use errors::{NodeIdConstructionError, NodeIdParseError};
use hash::compute_hash;

/// Exactly 26 base32 characters (the encoded form of a 128-bit hash).
const HASH_SUFFIX_LEN: usize = 26;

/// A content-addressed node identifier.
///
/// Constructed via [`NodeId::new`] or [`NodeId::parse`]. The wire form
/// (e.g. for serialization to NDJSON shards or for log lines) is
/// [`NodeId::as_str`]. The component accessors ([`NodeId::kind`],
/// [`NodeId::repo`], [`NodeId::hash_suffix`]) parse on demand from the
/// canonical string; no parsed-form cache.
///
/// `Box<str>` rather than `String` for memory compactness (16 bytes
/// vs. 24 on 64-bit). Most consumers will store many NodeIds in
/// collections, so the per-instance saving compounds.
///
/// `Serialize` is `#[serde(transparent)]` (emits as a bare JSON
/// string). `Deserialize` is implemented manually to route through
/// [`NodeId::parse`], so the invariant that every `NodeId` has a
/// well-formed canonical shape is enforced even at deserialization
/// boundaries. Without this, an untrusted NDJSON shard could
/// produce a `NodeId` whose [`NodeId::kind`] would panic at runtime.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Ord, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct NodeId(Box<str>);

impl<'de> Deserialize<'de> for NodeId {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        // Deserialize the transparent string form, then route through
        // parse to enforce the canonical-shape invariant.
        let s = <String as Deserialize>::deserialize(d)?;
        NodeId::parse(&s).map_err(serde::de::Error::custom)
    }
}

impl NodeId {
    /// Construct a NodeId for a symbol at a given path with a given name.
    ///
    /// Returns [`NodeIdConstructionError`] if `repo` is empty or
    /// contains `:`. Other inputs (file_path, symbol_name) are not
    /// validated at this layer — semantic validity per-kind is the
    /// caller's responsibility (e.g., the `File` struct constructor in
    /// commit 1.6 will enforce that File IDs have a non-empty
    /// file_path).
    ///
    /// The construction is deterministic: same inputs always produce
    /// the same NodeId, on any machine, any OS, any build of the
    /// crate. This is the foundation for Option C's per-file fragment
    /// merge story.
    pub fn new(
        kind: NodeKind,
        repo: &str,
        file_path: &str,
        symbol_name: &str,
    ) -> Result<Self, NodeIdConstructionError> {
        if repo.is_empty() {
            return Err(NodeIdConstructionError::EmptyRepo);
        }
        if repo.contains(':') {
            return Err(NodeIdConstructionError::RepoContainsColon { given: repo.into() });
        }

        let hash = compute_hash(kind, repo, file_path, symbol_name);
        let encoded = BASE32_NOPAD.encode(&hash).to_lowercase();
        debug_assert_eq!(
            encoded.len(),
            HASH_SUFFIX_LEN,
            "base32 encoding of 16 bytes should be 26 chars"
        );
        let id = format!("{}:{}:{}", kind.name(), repo, encoded);
        Ok(NodeId(id.into_boxed_str()))
    }
}

impl std::fmt::Display for NodeId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
