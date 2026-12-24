//! Qualified names and identifiers.

use super::*;

/// The last segment is the name and the one before it, if any, its qualifier.
/// Every segment must be an identifier.
pub(in crate::relationships) fn qualified_ref<'a>(
    segments: impl Iterator<Item = &'a str>,
) -> Option<SymbolRef> {
    let segments: Vec<&str> = segments.collect();
    if segments.is_empty() || !segments.iter().all(|segment| is_identifier(segment)) {
        return None;
    }
    let name = segments[segments.len() - 1];
    Some(match segments.len() {
        1 => SymbolRef::any(name),
        len => SymbolRef {
            name: name.to_owned(),
            scope: Scope::Qualifier(segments[len - 2].to_owned()),
        },
    })
}

pub(in crate::relationships) fn is_identifier(value: &str) -> bool {
    let mut characters = value.chars();
    matches!(characters.next(), Some(character) if character == '_' || character.is_ascii_alphabetic())
        && characters.all(|character| character == '_' || character.is_ascii_alphanumeric())
}
