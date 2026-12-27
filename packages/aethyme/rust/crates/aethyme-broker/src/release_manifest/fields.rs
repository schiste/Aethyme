//! Checking the individual manifest fields.

use super::*;

pub(super) fn required_binaries() -> Vec<String> {
    REQUIRED_RELEASE_BINARIES
        .iter()
        .map(|binary| (*binary).to_string())
        .collect()
}

pub(super) fn validate_digest(label: &str, digest: &str) -> Result<(), String> {
    if digest.len() != 64 || !is_lower_hex(digest) {
        return Err(format!("{label} SHA-256 is invalid"));
    }
    Ok(())
}

pub(super) fn is_lower_hex(value: &str) -> bool {
    value
        .bytes()
        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub(super) fn valid_version(version: &str) -> bool {
    Version::parse(version).is_ok()
}
