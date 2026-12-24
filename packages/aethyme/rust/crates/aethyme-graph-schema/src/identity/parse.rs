//! Parsing and validating the canonical string form.

use super::{HASH_SUFFIX_LEN, NodeId, NodeIdParseError};
use crate::NodeKind;

impl NodeId {
    /// Parse a NodeId from its canonical string form.
    ///
    /// Validates the three-component shape, the kind component
    /// (must be a known [`NodeKind`]), and the hash suffix
    /// (must be exactly 26 chars of lowercase base32). Does not
    /// verify that the hash was computed over the inputs that
    /// would round-trip to this kind/repo — that's not knowable
    /// from the ID alone.
    pub fn parse(s: &str) -> Result<Self, NodeIdParseError> {
        let parts: Vec<&str> = s.splitn(3, ':').collect();
        if parts.len() != 3 {
            return Err(NodeIdParseError::WrongComponentCount {
                given: s.into(),
                found: parts.len(),
            });
        }
        let (kind_str, repo, hash) = (parts[0], parts[1], parts[2]);

        if kind_str.is_empty() {
            return Err(NodeIdParseError::EmptyKindComponent { given: s.into() });
        }
        // Validate kind is a known variant — this is the strongest
        // cheap check we can do without recomputing the hash.
        NodeKind::from_name(kind_str).map_err(|_| NodeIdParseError::UnknownKind {
            given: s.into(),
            kind_str: kind_str.into(),
        })?;

        if repo.is_empty() {
            return Err(NodeIdParseError::EmptyRepoComponent { given: s.into() });
        }

        if hash.len() != HASH_SUFFIX_LEN {
            return Err(NodeIdParseError::WrongHashLength {
                given: s.into(),
                hash_len: hash.len(),
            });
        }
        // Validate hash chars are lowercase base32 alphabet
        // (RFC 4648 alphabet, lowercased = abcdefghijklmnopqrstuvwxyz234567).
        for c in hash.chars() {
            if !is_lowercase_base32_char(c) {
                return Err(NodeIdParseError::InvalidHashChar {
                    given: s.into(),
                    invalid_char: c,
                });
            }
        }

        Ok(NodeId(s.to_owned().into_boxed_str()))
    }
}

fn is_lowercase_base32_char(c: char) -> bool {
    matches!(c, 'a'..='z' | '2'..='7')
}
