//! Token boundaries.

use super::*;

/// Whether an identifier sub-token (lowercase) matches a request term's
/// stem: the token starts with the stem, or stems to it.
pub(in crate::explore) fn token_matches(token: &str, term_stem: &str) -> bool {
    token.starts_with(term_stem) || stem(token) == term_stem
}

/// The part of a stem every surface form it comes from starts with: a
/// restored `y` (`retries` -> `retry`) is not in `retri...`.
fn probe(term_stem: &str) -> &str {
    term_stem.strip_suffix('y').unwrap_or(term_stem)
}

/// Whether `lower` (lowercase text) could hold a match for the stem at all.
pub(in crate::explore) fn may_contain(lower: &str, term_stem: &str) -> bool {
    lower.contains(probe(term_stem))
}

/// Byte offsets of identifier sub-tokens in `text` that match `term_stem`
/// (see [`token_matches`]). A sub-token starts at the start of the text,
/// after a non-alphanumeric byte, or at a camelCase or digit-to-letter
/// transition. The stem may also run across a camelCase boundary
/// (`backoff` in `backOff`). `lower` must be `text.to_ascii_lowercase()`.
pub(in crate::explore) fn boundary_matches<'a>(
    text: &'a str,
    lower: &'a str,
    term_stem: &'a str,
) -> impl Iterator<Item = usize> + 'a {
    let bytes = text.as_bytes();
    lower
        .match_indices(probe(term_stem))
        .map(|(at, _)| at)
        .filter(move |&at| {
            let starts_token = at == 0 || {
                let prev = bytes[at - 1];
                !prev.is_ascii_alphanumeric()
                    || (bytes[at].is_ascii_uppercase() && prev.is_ascii_lowercase())
                    || (prev.is_ascii_digit() && bytes[at].is_ascii_alphabetic())
            };
            starts_token
                && (lower[at..].starts_with(term_stem)
                    || stem(&lower[at..sub_token_end(bytes, at)]) == term_stem)
        })
}
