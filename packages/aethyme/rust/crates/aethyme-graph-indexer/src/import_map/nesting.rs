//! Refusing source nested too deeply to parse.

use super::*;

/// Deepest bracket nesting a file may have and still be parsed. The parsers
/// recurse per level, so a pathological file would overflow a thread's stack
/// and abort the whole process; real code stays far below this.
const MAX_NESTING: usize = 256;

/// Stack of each extraction thread, for the parsers' recursion.
pub(in crate::import_map) const EXTRACT_STACK_BYTES: usize = 64 * 1024 * 1024;

/// Whether bracket nesting stays within [`MAX_NESTING`]. Quotes and comments
/// are not tracked: over-counting only skips a file that is hostile anyway.
pub(in crate::import_map) fn nesting_within_limit(bytes: &[u8]) -> bool {
    let mut depth = 0_usize;
    for byte in bytes {
        match byte {
            b'(' | b'[' | b'{' => {
                depth += 1;
                if depth > MAX_NESTING {
                    return false;
                }
            }
            b')' | b']' | b'}' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    true
}

/// Languages whose parsers recurse per bracket level.
pub(in crate::import_map) fn is_nesting_checked(lang: Lang) -> bool {
    matches!(
        lang,
        Lang::TypeScript | Lang::JavaScript | Lang::Python | Lang::Rust | Lang::Php
    )
}
