//! One spelling of a path.

use super::*;

/// A requirement path in one spelling: no `.` or empty components, no
/// leading or trailing `/`. `..` is refused.
pub(super) fn normalize_path(path: &str) -> Result<String, ResolutionError> {
    let mut components = Vec::new();
    for component in path.split('/') {
        match component {
            "" | "." => {}
            ".." => {
                return Err(invalid(format!(
                    "requirement path {path:?} leaves the tree"
                )));
            }
            other => components.push(other),
        }
    }
    if components.is_empty() {
        return Err(invalid(format!("requirement path {path:?} names nothing")));
    }
    Ok(components.join("/"))
}

/// One path component as a case- and normalization-insensitive file
/// system sees it: NFC, without HFS+ ignorable code points, without an NTFS
/// stream suffix or trailing dots and spaces, lowercased.
fn fold_component(component: &str) -> String {
    let composed: String = component
        .nfc()
        .filter(|c| {
            !matches!(
                c,
                '\u{200C}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{206A}'..='\u{206F}' | '\u{FEFF}'
            )
        })
        .collect();
    let stem = composed.split(':').next().unwrap_or_default();
    stem.trim_end_matches(['.', ' ']).to_lowercase()
}

pub(super) fn fold_path(path: &str) -> String {
    path.split('/')
        .filter(|c| !c.is_empty() && *c != ".")
        .map(fold_component)
        .collect::<Vec<_>>()
        .join("/")
}
