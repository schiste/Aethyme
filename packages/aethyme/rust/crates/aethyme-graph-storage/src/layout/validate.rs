//! Refusing names that would escape the graph directory.

/// Validate that a source path can be safely turned into a fragment
/// filename. Path-traversal (`..`), absolute paths, and Windows
/// drive prefixes are rejected to defend against pathological
/// indexer inputs from rewriting outside the graph directory.
pub fn validate_source_path(source_path: &str) -> Result<(), InvalidPath> {
    if source_path.is_empty() {
        return Err(InvalidPath::Empty);
    }
    if source_path.starts_with('/')
        || source_path.starts_with('\\')
        || (source_path.len() >= 2 && source_path.as_bytes()[1] == b':')
    {
        return Err(InvalidPath::Absolute {
            given: source_path.into(),
        });
    }
    for component in source_path.split(['/', '\\']) {
        if component == ".." {
            return Err(InvalidPath::Traversal {
                given: source_path.into(),
            });
        }
    }
    Ok(())
}

/// Validate that a module name can be safely turned into a shard
/// filename. Rejects path-meaningful characters that would let the
/// shard escape the `_index/` directory.
pub fn validate_module_name(module: &str) -> Result<(), InvalidPath> {
    if module.is_empty() {
        return Err(InvalidPath::Empty);
    }
    for c in module.chars() {
        if matches!(c, '/' | '\\' | ':' | '\n' | '\r' | '\t' | '\0') {
            return Err(InvalidPath::InvalidChar {
                given: module.into(),
                invalid_char: c,
            });
        }
    }
    if module == "." || module == ".." {
        return Err(InvalidPath::Traversal {
            given: module.into(),
        });
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InvalidPath {
    Empty,
    Absolute { given: Box<str> },
    Traversal { given: Box<str> },
    InvalidChar { given: Box<str>, invalid_char: char },
}

impl std::fmt::Display for InvalidPath {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => f.write_str("path or module name is empty"),
            Self::Absolute { given } => write!(
                f,
                "path {given:?} is absolute; expected a repo-relative path"
            ),
            Self::Traversal { given } => write!(
                f,
                "path {given:?} contains a `..` component, which is \
                 not allowed in fragment paths"
            ),
            Self::InvalidChar {
                given,
                invalid_char,
            } => write!(f, "name {given:?} contains invalid char {invalid_char:?}"),
        }
    }
}

impl std::error::Error for InvalidPath {}
