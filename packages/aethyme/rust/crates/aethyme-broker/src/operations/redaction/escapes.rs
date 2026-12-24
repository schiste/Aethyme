//! Consuming terminal escape sequences.

use super::*;

pub(super) fn consume_csi_sequence(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    for character in chars.by_ref() {
        if ('@'..='~').contains(&character) {
            break;
        }
    }
}

pub(super) fn consume_escape_intermediate_sequence(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    first: char,
) {
    // ISO-2022 character-set designations such as ESC ( B have one or more
    // intermediate bytes before their final byte. Consume the whole sequence
    // so its final byte cannot splice into a credential marker.
    if !('\x20'..='\x2f').contains(&first) {
        return;
    }
    for character in chars.by_ref() {
        if ('\x30'..='\x7e').contains(&character) {
            break;
        }
    }
}

pub(super) fn consume_terminated_escape_sequence(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    bell_terminates: bool,
) {
    while let Some(character) = chars.next() {
        if (bell_terminates && character == '\x07') || character == '\u{009c}' {
            break;
        }
        if character == '\x1b' && chars.peek() == Some(&'\\') {
            chars.next();
            break;
        }
    }
}

/// Decode stderr lossily while preserving raw C1 bytes as control characters.
/// `from_utf8_lossy` would replace a standalone 0x80..=0x9f byte, preventing
/// the terminal parser from consuming a C1 control string around a marker.
pub(super) fn decode_stderr_preserving_c1(stderr: &[u8]) -> String {
    let mut decoded = String::with_capacity(stderr.len());
    let mut index = 0;
    while index < stderr.len() {
        let byte = stderr[index];
        if byte < 0x80 {
            decoded.push(char::from(byte));
            index += 1;
            continue;
        }
        if (0x80..=0x9f).contains(&byte) {
            decoded.push(char::from(byte));
            index += 1;
            continue;
        }

        let width = match byte {
            0xc2..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf4 => 4,
            _ => 1,
        };
        let end = index.saturating_add(width);
        if width == 1 || end > stderr.len() {
            decoded.push(char::REPLACEMENT_CHARACTER);
            index += 1;
            continue;
        }
        match std::str::from_utf8(&stderr[index..end]) {
            Ok(valid) => {
                decoded.push_str(valid);
                index = end;
            }
            Err(_) => {
                decoded.push(char::REPLACEMENT_CHARACTER);
                index += 1;
            }
        }
    }
    decoded
}
