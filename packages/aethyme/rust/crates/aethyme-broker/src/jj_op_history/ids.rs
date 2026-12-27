//! Operation ids and walk errors.

use super::*;

impl WalkError {
    pub(crate) fn reason(self) -> &'static str {
        match self {
            Self::HeadsUnreadable => "operation_heads_unreadable",
            Self::NoHeads => "no_operation_heads",
            Self::OperationMissing => "reachable_operation_missing",
            Self::OperationUnreadable => "operation_unreadable",
            Self::ViewMissing => "reachable_view_missing",
            Self::ViewUnreadable => "head_view_unreadable",
            Self::WorkspacesUnreadable => "workspace_store_unreadable",
            Self::WorkspaceNotIndexed => "workspace_not_indexed",
            Self::WorkspaceMissing => "workspace_missing",
            Self::CheckoutUnreadable => "workspace_checkout_unreadable",
            Self::QuarantineUnreadable => "quarantine_unreadable",
        }
    }
}

/// Whether `name` is a JJ object id as the store names its files.
pub(super) fn is_id(name: &str) -> bool {
    !name.is_empty()
        && name.len().is_multiple_of(2)
        && name
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// The root operation's id is all zeros and need not exist on disk.
pub(super) fn is_root(id: &str) -> bool {
    id.bytes().all(|byte| byte == b'0')
}

pub(super) fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push(char::from(DIGITS[usize::from(byte >> 4)]));
        text.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
    text
}
