//! Whether a mode or object id is one Git writes.

use super::*;

fn valid_git_mode(field: &[u8]) -> bool {
    field.len() == 6 && field.iter().all(|byte| (b'0'..=b'7').contains(byte))
}

pub(in super::super) fn valid_tree_entry_mode_type(mode: &[u8], object_type: &[u8]) -> bool {
    valid_git_mode(mode)
        && match mode {
            b"040000" => object_type == b"tree",
            b"100644" | b"100755" | b"120000" => object_type == b"blob",
            b"160000" => object_type == b"commit",
            _ => false,
        }
}

pub(super) fn valid_index_entry_mode(mode: &[u8]) -> bool {
    valid_git_mode(mode) && matches!(mode, b"100644" | b"100755" | b"120000" | b"160000")
}

pub(in super::super) fn valid_git_object_id(field: &[u8]) -> bool {
    matches!(field.len(), 40 | 64) && field.iter().all(u8::is_ascii_hexdigit)
}
