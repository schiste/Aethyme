//! Secret values and assignments.

use super::*;

pub(super) fn sized_value(text: &str) -> Option<usize> {
    SIZED_PREFIXES
        .iter()
        .flat_map(|(prefix, length, alphabet)| {
            text.match_indices(prefix).filter_map(|(index, _)| {
                let value = text[index + prefix.len()..]
                    .chars()
                    .take_while(|character| alphabet(*character))
                    .take(*length)
                    .count();
                (value == *length && at_token_boundary(text, index)).then_some(index)
            })
        })
        .min()
}

/// `password: "hunter2"`, `"api_key": "abc"` or `token: abc123`, but not
/// `token: Token,`, `password: String` or `secret: &str`.
pub(super) fn colon_assignment(lower: &str) -> Option<usize> {
    COLON_KEYS
        .iter()
        .flat_map(|key| {
            lower.match_indices(key).filter_map(|(index, _)| {
                let after = lower[index + key.len()..]
                    .strip_prefix(['"', '\'', '`'])
                    .unwrap_or(&lower[index + key.len()..]);
                let value = after.trim_start_matches([' ', '\t']).strip_prefix(':')?;
                let value = value.lines().next().unwrap_or("").trim();
                is_credential_value(value).then_some(index)
            })
        })
        .min()
}

fn is_credential_value(value: &str) -> bool {
    if let Some(quote) = value.chars().next().filter(|c| matches!(c, '"' | '\'')) {
        return value[1..].find(quote).is_some_and(|end| end > 0);
    }
    // Unquoted, as in YAML: one word holding a digit. Code carries a type or an
    // identifier here, which ends in punctuation or has no digit.
    !value.is_empty()
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '+' | '/' | '='))
        && value.chars().any(|c| c.is_ascii_digit())
}

/// `SIGNING_KEY=value` in an environment file: an upper-case name ending in
/// `_KEY` with a value after it.
pub(super) fn upper_snake_key_assignment(text: &str) -> Option<usize> {
    text.match_indices('=').find_map(|(equals, _)| {
        let name_start = text[..equals]
            .rfind(|c: char| !(c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_'))
            .map_or(0, |index| {
                // The scan stopped at a character that may be several bytes.
                index + text[index..].chars().next().map_or(1, char::len_utf8)
            });
        let has_value = text[equals + 1..]
            .chars()
            .next()
            .is_some_and(|c| !c.is_whitespace());
        (text[name_start..equals].ends_with("_KEY") && has_value).then_some(name_start)
    })
}
