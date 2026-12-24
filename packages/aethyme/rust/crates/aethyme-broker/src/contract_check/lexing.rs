//! Small text parsing steps.

pub(super) fn skip_ws(chars: &[char], cursor: &mut usize) -> bool {
    while *cursor < chars.len() && chars[*cursor].is_whitespace() {
        *cursor += 1;
    }
    true
}

pub(super) fn expect(chars: &[char], cursor: &mut usize, expected: char) -> bool {
    if chars.get(*cursor) == Some(&expected) {
        *cursor += 1;
        true
    } else {
        false
    }
}

pub(super) fn expect_checked(chars: &[char], cursor: &mut usize) -> bool {
    match chars.get(*cursor) {
        Some('x') | Some('X') => {
            *cursor += 1;
            true
        }
        _ => false,
    }
}
