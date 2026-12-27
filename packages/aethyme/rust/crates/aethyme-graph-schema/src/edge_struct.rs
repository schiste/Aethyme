//! The full `Edge` struct with its per-kind attributes.
//!
//! Schema doc §4: every edge carries the common envelope (src, dst,
//! kind, confidence, source) plus optional cross-language markers
//! and zero or more call-site / use-site records. Per-edge-kind
//! attributes (`import_path` on Imports, `decision_status` on
//! Decides, etc.) live in the strongly-typed [`EdgeAttributes`]
//! enum, which is the single source of truth for the edge's kind.

use serde::{Deserialize, Serialize};

mod attributes;
mod edge;
mod hints;

pub use attributes::EdgeAttributes;
pub use edge::Edge;
pub use hints::{
    ALL_DECISION_STATUSES, ALL_REFERENCE_KIND_HINTS, DecisionStatus, ReferenceKindHint,
};

// ─── EdgeSite ────────────────────────────────────────────────────────

/// One call site / use site / write site for a multi-edge.
///
/// Per the schema's multi-edge policy: when `a:foo` calls `b:bar`
/// from three call sites, we emit ONE Edge with three EdgeSite
/// entries (not three separate Edges). This preserves the "one
/// logical edge per (src, dst, kind)" property while keeping site
/// detail addressable.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct EdgeSite {
    pub line: u32,
    pub is_in_branch: bool,
    pub is_in_loop: bool,
    /// Language-specific site kind: "direct", "virtual",
    /// "dynamic", "via_trait", "default_arg", etc. Kept as
    /// Box<str> for flexibility; canonical English-snake_case
    /// values are conventional but not enforced.
    pub kind_tag: Box<str>,
}
