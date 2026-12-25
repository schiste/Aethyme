//! Recognising cache keys, shared stores and the repository.

use super::*;

pub(super) fn is_lowercase_hex(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub(super) fn is_preparation_cache_key(value: &str) -> bool {
    is_lowercase_hex(value, 12)
}

/// The repository-wide package-manager store beside the digest keys.
pub(super) fn is_shared_package_store(value: &str) -> bool {
    value == crate::preparation::package_store::SHARED_PACKAGE_STORE_DIR
}

pub(super) fn preparation_cache_repository_identity(name: &str) -> Option<(&str, bool)> {
    if is_lowercase_hex(name, 64) {
        return Some((name, false));
    }

    let (repository, retired_suffix) = name.split_once(".retired-")?;
    if !is_lowercase_hex(repository, 64) {
        return None;
    }
    let (timestamp_text, process_id_text) = retired_suffix.split_once('-')?;
    let timestamp = timestamp_text.parse::<u128>().ok()?;
    let process_id = process_id_text.parse::<u32>().ok()?;
    if process_id == 0
        || timestamp.to_string() != timestamp_text
        || process_id.to_string() != process_id_text
    {
        return None;
    }
    Some((repository, true))
}
