//! Session ids in file names and text.

use super::*;

/// True for a canonical 8-4-4-4-12 hexadecimal UUID.
pub(crate) fn is_uuid(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 36
        && bytes.iter().enumerate().all(|(index, byte)| match index {
            8 | 13 | 18 | 23 => *byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        })
}

fn uuid_byte(byte: u8) -> bool {
    byte.is_ascii_hexdigit() || byte == b'-'
}

/// Every UUID in `text` that stands on its own (not part of a longer run of
/// hexadecimal digits and dashes), lowercased, first occurrence first.
pub(crate) fn uuids_in(text: &str) -> Vec<String> {
    let bytes = text.as_bytes();
    let mut found: Vec<String> = Vec::new();
    let mut index = 0;
    while index + 36 <= bytes.len() {
        let window = &bytes[index..index + 36];
        let standalone = (index == 0 || !uuid_byte(bytes[index - 1]))
            && (index + 36 == bytes.len() || !uuid_byte(bytes[index + 36]));
        if standalone
            && let Ok(candidate) = std::str::from_utf8(window)
            && is_uuid(candidate)
        {
            let lowered = candidate.to_ascii_lowercase();
            if !found.contains(&lowered) {
                found.push(lowered);
            }
            index += 36;
            continue;
        }
        index += 1;
    }
    found
}

/// The agent session id a transcript's file name carries, if any.
///
/// Codex: `rollout-<timestamp>-<uuid>.jsonl` (optionally `.zst`). Claude:
/// `<uuid>.jsonl` (optionally `.zst`).
pub(crate) fn session_id_from_file_name(provider: Provider, name: &str) -> Option<String> {
    let name = name.strip_suffix(ARCHIVE_SUFFIX).unwrap_or(name);
    let stem = name.strip_suffix(".jsonl")?;
    match provider {
        Provider::Codex => {
            if !stem.starts_with("rollout-") {
                return None;
            }
            let tail = stem.get(stem.len().checked_sub(36)?..)?;
            let separated = stem.as_bytes().get(stem.len().checked_sub(37)?) == Some(&b'-');
            (separated && is_uuid(tail)).then(|| tail.to_ascii_lowercase())
        }
        Provider::Claude => is_uuid(stem).then(|| stem.to_ascii_lowercase()),
    }
}
