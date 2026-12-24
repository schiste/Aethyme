//! Digests, paths and real directories.

use super::*;

/// Release an operation's contribution root. Its source stays while any
/// other root, lease or pin reaches it.
pub fn release_retention(
    store: &mut CollaborationStore,
    operation_id: &str,
) -> Result<bool, GcError> {
    Ok(store.connection().execute(
        "UPDATE retention_roots SET released_ms = ?2
         WHERE operation_id = ?1 AND kind = 'contribution' AND released_ms IS NULL",
        rusqlite::params![operation_id, now_ms()],
    )? > 0)
}

pub(super) fn parse_hex_digest(text: &str) -> Option<ObjectDigest> {
    if text.len() != 64
        || !text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return None;
    }
    let mut bytes = [0; 32];
    for (i, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(ObjectDigest::from_bytes(bytes))
}

/// The digest an object relpath names; `None` for anything else.
pub(super) fn object_digest(relpath: &str) -> Option<ObjectDigest> {
    let rest = relpath.strip_prefix("objects/sha256/")?;
    let (prefix, name) = rest.split_once('/')?;
    if prefix.len() != 2 {
        return None;
    }
    parse_hex_digest(&format!("{prefix}{name}"))
}

pub(super) fn object_relpath(digest: &ObjectDigest) -> String {
    let hex = digest.hex();
    format!("objects/sha256/{}/{}", &hex[..2], &hex[2..])
}
