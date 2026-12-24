//! Small decoding helpers of the file operations.

use super::*;

pub(super) fn lower_hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    }
}

pub(super) fn invalid_file_operations(message: impl Into<String>) -> Failure {
    Failure::refused(
        "invalid_file_operations",
        message,
        "provide the bounded experimental file-operation JSON described by aethyme collab --help",
    )
}
