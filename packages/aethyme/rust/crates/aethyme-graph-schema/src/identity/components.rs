//! Reading the components back out of a [`NodeId`].

use super::{HASH_SUFFIX_LEN, NodeId};
use crate::NodeKind;

impl NodeId {
    /// The canonical string form (`<kind>:<repo>:<hash>`).
    ///
    /// This is the form that appears in fragments, on the wire, and
    /// in log lines. Equal NodeIds always have equal `as_str()`
    /// output (the inverse holds too: equal strings ↔ equal IDs).
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The node kind, parsed from the leading `<kind>:` component.
    ///
    /// This is infallible at the API level because [`NodeId::new`]
    /// and [`NodeId::parse`] both validate the kind component at
    /// construction time. Panics here would indicate a NodeId
    /// constructed by some non-canonical path — which is impossible
    /// given the private field.
    pub fn kind(&self) -> NodeKind {
        let kind_str = self.0.split_once(':').map(|(k, _)| k).unwrap_or("");
        NodeKind::from_name(kind_str)
            .expect("NodeId invariant: kind component is always a known NodeKind")
    }

    /// The repo namespace, parsed from the middle `:<repo>:` component.
    pub fn repo(&self) -> &str {
        // Skip past the first colon (after kind), then up to the
        // next colon.
        let after_kind = self.0.split_once(':').map(|(_, r)| r).unwrap_or("");
        after_kind.split_once(':').map(|(r, _)| r).unwrap_or("")
    }

    /// The base32 hash suffix, the last 26 chars of the canonical form.
    pub fn hash_suffix(&self) -> &str {
        let len = self.0.len();
        debug_assert!(len >= HASH_SUFFIX_LEN);
        &self.0[len - HASH_SUFFIX_LEN..]
    }
}
