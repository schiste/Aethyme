//! Mapping loader failures to configuration errors.

use super::*;

pub(super) fn loader_error(path: &Path, error: &noyalib::Error) -> ConfigSourceError {
    let location = error
        .location()
        .filter(|location| location.line() > 0)
        .map(|location| Location {
            line: location.line(),
            column: location.column().max(1),
        });
    let (code, message) = match error {
        noyalib::Error::DuplicateKeyAt { key, .. } => (
            "yaml_duplicate_key",
            format!("duplicate key `{key}`; each key may appear once"),
        ),
        noyalib::Error::MoreThanOneDocument => (
            "yaml_multiple_documents",
            "multi-document YAML streams are not accepted; keep one document per file".to_string(),
        ),
        noyalib::Error::RepetitionLimitExceeded | noyalib::Error::Budget(..) => (
            "yaml_alias_budget",
            format!(
                "YAML exceeds the configuration expansion budget (at most \
                 {YAML_ALIAS_EXPANSION_CAP} expansions per anchor, {YAML_NODE_CAP} nodes): {error}"
            ),
        ),
        _ => ("yaml_syntax", error.to_string()),
    };
    // Some variants carry their location only inside the message.
    let location = location.or_else(|| match error {
        noyalib::Error::DuplicateKeyAt { location, .. } => Some(Location {
            line: location.line(),
            column: location.column().max(1),
        }),
        _ => None,
    });
    ConfigSourceError::Invalid {
        path: path.to_path_buf(),
        location,
        key_path: match error {
            noyalib::Error::DuplicateKeyAt { path, .. } if !path.is_empty() => Some(path.clone()),
            _ => None,
        },
        code,
        message,
    }
}
