//! Construction and parse errors.

use super::HASH_SUFFIX_LEN;

/// Error returned by [`NodeId::new`](super::NodeId::new) when input validation fails.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeIdConstructionError {
    /// `repo` was the empty string.
    EmptyRepo,
    /// `repo` contained a `:` character, which would make the
    /// resulting `<kind>:<repo>:<hash>` form ambiguous to parse.
    RepoContainsColon { given: Box<str> },
}

impl std::fmt::Display for NodeIdConstructionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NodeIdConstructionError::EmptyRepo => {
                f.write_str("NodeId construction: repo must not be empty")
            }
            NodeIdConstructionError::RepoContainsColon { given } => {
                write!(
                    f,
                    "NodeId construction: repo {given:?} contains ':', \
                     which would make the parsed form ambiguous"
                )
            }
        }
    }
}

impl std::error::Error for NodeIdConstructionError {}

/// Error returned by [`NodeId::parse`](super::NodeId::parse) when the input string is not a
/// well-formed NodeId.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeIdParseError {
    /// The input did not have exactly three colon-separated components.
    WrongComponentCount { given: Box<str>, found: usize },
    /// The first component (before the first `:`) was empty.
    EmptyKindComponent { given: Box<str> },
    /// The first component was non-empty but did not match any known
    /// [`NodeKind`](crate::NodeKind).
    UnknownKind { given: Box<str>, kind_str: Box<str> },
    /// The middle component (between the two `:`) was empty.
    EmptyRepoComponent { given: Box<str> },
    /// The last component was not exactly 26 chars.
    WrongHashLength { given: Box<str>, hash_len: usize },
    /// The last component contained a char outside the lowercase
    /// base32 alphabet.
    InvalidHashChar { given: Box<str>, invalid_char: char },
}

impl std::fmt::Display for NodeIdParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NodeIdParseError::WrongComponentCount { given, found } => write!(
                f,
                "NodeId parse: expected 3 colon-separated components, \
                 found {found} in {given:?}"
            ),
            NodeIdParseError::EmptyKindComponent { given } => write!(
                f,
                "NodeId parse: kind component (before first ':') is \
                 empty in {given:?}"
            ),
            NodeIdParseError::UnknownKind { given, kind_str } => write!(
                f,
                "NodeId parse: kind component {kind_str:?} is not a \
                 known NodeKind in {given:?}"
            ),
            NodeIdParseError::EmptyRepoComponent { given } => write!(
                f,
                "NodeId parse: repo component (between the two ':') is \
                 empty in {given:?}"
            ),
            NodeIdParseError::WrongHashLength { given, hash_len } => write!(
                f,
                "NodeId parse: hash component should be exactly \
                 {HASH_SUFFIX_LEN} chars, got {hash_len} in {given:?}"
            ),
            NodeIdParseError::InvalidHashChar {
                given,
                invalid_char,
            } => write!(
                f,
                "NodeId parse: hash component contains invalid char \
                 {invalid_char:?} (lowercase base32 alphabet only) in \
                 {given:?}"
            ),
        }
    }
}

impl std::error::Error for NodeIdParseError {}
