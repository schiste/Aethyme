//! Per-edge-kind attributes, which also determine the edge kind.

use serde::{Deserialize, Serialize};

use super::{DecisionStatus, ReferenceKindHint};
use crate::edges::EdgeKind;

/// Per-edge-kind structured attributes.
///
/// The discriminant of this enum IS the edge's kind. [`Edge::kind`](super::Edge::kind)
/// returns it via a small lookup, so the (kind, attributes) pair
/// can never drift out of sync — the kind is derived from the
/// attributes, not stored alongside them.
///
/// Uses serde's default (externally tagged) representation rather
/// than internally / adjacently tagged. This is the form bincode 1
/// can actually serialize and deserialize — the tagged variants
/// produce a `DeserializeAnyNotSupported` error from bincode
/// because they require peeking at the discriminator field.
/// Externally tagged JSON looks like `{"imports": {...}}` (variant
/// name is the field key); slightly less self-explanatory than
/// `{"kind": "imports", ...}` but it works on every serde format.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EdgeAttributes {
    Contains,
    Defines,
    Imports {
        import_path: Box<str>,
        is_namespace: bool,
        is_default: bool,
        is_named: bool,
    },
    Calls,
    Implements,
    Inherits,
    Reads,
    Uses,
    Writes,
    Mocks,
    Tests {
        assertion_count: Option<u32>,
    },
    Configures {
        read_at_runtime: bool,
    },
    Decides {
        decision_status: DecisionStatus,
    },
    Deprecates {
        since_version: Option<Box<str>>,
    },
    Documents,
    References {
        kind_hint: ReferenceKindHint,
    },
    Authorizes,
    Exposes,
    ForwardsTo,
    InstallsMiddleware,
    IssuesCredential,
    StoresCredential,
    UsesCredential,
    ValidatesCredential,
    RewritesHeader,
    TestedBy,
}

impl EdgeAttributes {
    /// Map attributes to the canonical edge kind.
    pub const fn kind(&self) -> EdgeKind {
        match self {
            EdgeAttributes::Contains => EdgeKind::Contains,
            EdgeAttributes::Defines => EdgeKind::Defines,
            EdgeAttributes::Imports { .. } => EdgeKind::Imports,
            EdgeAttributes::Calls => EdgeKind::Calls,
            EdgeAttributes::Implements => EdgeKind::Implements,
            EdgeAttributes::Inherits => EdgeKind::Inherits,
            EdgeAttributes::Reads => EdgeKind::Reads,
            EdgeAttributes::Uses => EdgeKind::Uses,
            EdgeAttributes::Writes => EdgeKind::Writes,
            EdgeAttributes::Mocks => EdgeKind::Mocks,
            EdgeAttributes::Tests { .. } => EdgeKind::Tests,
            EdgeAttributes::Configures { .. } => EdgeKind::Configures,
            EdgeAttributes::Decides { .. } => EdgeKind::Decides,
            EdgeAttributes::Deprecates { .. } => EdgeKind::Deprecates,
            EdgeAttributes::Documents => EdgeKind::Documents,
            EdgeAttributes::References { .. } => EdgeKind::References,
            EdgeAttributes::Authorizes => EdgeKind::Authorizes,
            EdgeAttributes::Exposes => EdgeKind::Exposes,
            EdgeAttributes::ForwardsTo => EdgeKind::ForwardsTo,
            EdgeAttributes::InstallsMiddleware => EdgeKind::InstallsMiddleware,
            EdgeAttributes::IssuesCredential => EdgeKind::IssuesCredential,
            EdgeAttributes::StoresCredential => EdgeKind::StoresCredential,
            EdgeAttributes::UsesCredential => EdgeKind::UsesCredential,
            EdgeAttributes::ValidatesCredential => EdgeKind::ValidatesCredential,
            EdgeAttributes::RewritesHeader => EdgeKind::RewritesHeader,
            EdgeAttributes::TestedBy => EdgeKind::TestedBy,
        }
    }
}
