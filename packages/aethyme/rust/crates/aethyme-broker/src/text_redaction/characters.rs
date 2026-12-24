//! Character classes and token boundaries.

use super::*;

pub(super) fn is_upper_alphanumeric(character: char) -> bool {
    character.is_ascii_uppercase() || character.is_ascii_digit()
}

pub(super) fn is_url_safe_value(character: char) -> bool {
    character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.')
}

pub(super) fn is_marker_separator(character: char) -> bool {
    let code_point = u32::from(character);
    character.is_whitespace()
        || character.is_control()
        || DEFAULT_IGNORABLE_CODE_POINT_RANGES
            .iter()
            .any(|&(start, end)| (start..=end).contains(&code_point))
}

pub(super) fn at_token_boundary(text: &str, index: usize) -> bool {
    text[..index]
        .chars()
        .next_back()
        .is_none_or(|previous| !previous.is_ascii_alphanumeric() && previous != '-')
}
