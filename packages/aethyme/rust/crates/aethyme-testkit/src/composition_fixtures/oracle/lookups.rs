//! Element lookups, their bindings and event listeners.

use super::calls::arguments_text;

/// Ids looked up with `getElementById("x")` or `querySelector[All][<T>]("#x")`.
pub(in crate::composition_fixtures) fn id_refs(source: &str) -> Vec<String> {
    let mut out = Vec::new();
    for (at, needle) in source.match_indices("getElementById(\"") {
        let rest = &source[at + needle.len()..];
        if let Some(end) = rest.find('"') {
            out.push(rest[..end].to_owned());
        }
    }
    for (at, needle) in source.match_indices("querySelector") {
        let mut rest = &source[at + needle.len()..];
        rest = rest.strip_prefix("All").unwrap_or(rest);
        if let Some(generic) = rest.strip_prefix('<') {
            rest = generic.find('>').map_or("", |end| &generic[end + 1..]);
        }
        let Some(literal) = rest.strip_prefix("(\"").or_else(|| rest.strip_prefix("('")) else {
            continue;
        };
        if let Some(id) = literal.strip_prefix('#') {
            let end = id
                .find(|c: char| !(c.is_alphanumeric() || c == '-' || c == '_'))
                .unwrap_or(id.len());
            out.push(id[..end].to_owned());
        }
    }
    out
}

/// Names of `const`/`let` bindings initialized by looking up `id`.
pub(super) fn bindings(source: &str, id: &str) -> Vec<String> {
    source
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            let rest = line
                .strip_prefix("const ")
                .or_else(|| line.strip_prefix("let "))?;
            let (name, value) = rest.split_once('=')?;
            id_refs(value)
                .iter()
                .any(|found| found == id)
                .then(|| name.trim().to_owned())
        })
        .collect()
}

/// The argument text of every `addEventListener("<event>", …)` call.
pub(super) fn listener_arguments(source: &str, event: &str) -> Vec<String> {
    let needle = format!("addEventListener(\"{event}\"");
    source
        .match_indices(&needle)
        .filter_map(|(at, _)| {
            arguments_text(&source[at + "addEventListener(".len()..]).map(str::to_owned)
        })
        .collect()
}

pub(super) fn contains_word(text: &str, word: &str) -> bool {
    text.match_indices(word).any(|(at, _)| {
        let before = text[..at].chars().last();
        let after = text[at + word.len()..].chars().next();
        let boundary = |c: Option<char>| c.is_none_or(|c| !(c.is_alphanumeric() || c == '_'));
        boundary(before) && boundary(after)
    })
}
