//! Finding calls of a top-level PHP function in one line of source.

use super::*;

/// PHP keywords an expression, and so a call, can follow directly. After any
/// other word a name is declared (`function f(`), instantiated (`new F(`) or
/// merely mentioned in prose.
const EXPRESSION_KEYWORDS: &[&str] = &[
    "and",
    "case",
    "clone",
    "do",
    "echo",
    "else",
    "include",
    "include_once",
    "or",
    "print",
    "require",
    "require_once",
    "return",
    "throw",
    "xor",
    "yield",
];

pub(super) fn contains_top_level_call(line: &str, name: &str) -> bool {
    let compact = compact_code(line);
    if compact.contains(&format!("->{name}("))
        || compact.contains(&format!("?->{name}("))
        || compact.contains(&format!("::{name}("))
    {
        return false;
    }
    line.match_indices(name).any(|(start, _)| {
        line[start + name.len()..].trim_start().starts_with('(')
            && can_precede_a_call(&line[..start])
    })
}

/// Whether a function name right after `before` is in call position.
fn can_precede_a_call(before: &str) -> bool {
    if before
        .chars()
        .next_back()
        .is_some_and(|value| is_identifier_char(value) || value == '$')
    {
        return false;
    }
    let (rest, word) = split_trailing_word(before);
    if word.is_empty() {
        return true;
    }
    if word.eq_ignore_ascii_case("from") {
        return split_trailing_word(rest).1.eq_ignore_ascii_case("yield");
    }
    EXPRESSION_KEYWORDS
        .iter()
        .any(|keyword| word.eq_ignore_ascii_case(keyword))
}

/// Split off the identifier `text` ends with, ignoring trailing whitespace.
fn split_trailing_word(text: &str) -> (&str, &str) {
    let text = text.trim_end();
    let rest = text.trim_end_matches(is_identifier_char);
    (rest, &text[rest.len()..])
}
