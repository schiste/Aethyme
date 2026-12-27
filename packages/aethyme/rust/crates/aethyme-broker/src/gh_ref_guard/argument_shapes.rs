//! Recognising exact argument shapes.

use super::*;

pub(super) fn unverifiable(why: impl Into<String>) -> Verdict {
    Verdict::Unverifiable(why.into())
}

/// Exactly `<N> [--comment <text>|-c <text>]` after `pr close` or `pr reopen`:
/// neither form touches a ref. `pr close -d` and every other option are left
/// to the shared-branch and ownership checks (#393).
pub(super) fn is_close_or_reopen(tokens: &[&str]) -> bool {
    match tokens {
        [number] => is_number(number),
        // A comment starting with `-` could be read as an option, `-d`
        // among them, by a parser that differs from this one; refuse it.
        [number, "--comment" | "-c", text] => is_number(number) && !text.starts_with('-'),
        _ => false,
    }
}

pub(super) fn is_number(token: &str) -> bool {
    !token.is_empty() && token.bytes().all(|byte| byte.is_ascii_digit())
}

/// A lowercase hex object id. A head-deleting merge additionally requires it
/// to equal the full head commit the guard reads, so a short value can only
/// make GitHub refuse the merge, never widen what is checked.
pub(super) fn is_hex_sha(token: &str) -> bool {
    (1..=64).contains(&token.len())
        && token
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}
