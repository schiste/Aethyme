//! String literals that name data files.

use super::*;

/// Extensions of the files a string literal may name to count as reading data.
const DATA_EXTENSIONS: [&str; 13] = [
    "json", "jsonc", "yml", "yaml", "toml", "csv", "tsv", "ndjson", "jsonl", "xml", "sql",
    "graphql", "gql",
];

/// Whether `text` mentions any data extension at all; a cheap gate so files
/// that cannot name a data file skip the string walk.
pub(in crate::import_map) fn mentions_data_extension(text: &str) -> bool {
    DATA_EXTENSIONS
        .iter()
        .any(|ext| text.contains(&format!(".{ext}")))
}

/// A string literal that could be the path of a data file: a short single
/// token ending in a data extension, with no glob, placeholder or scheme.
fn is_data_path_literal(literal: &str) -> bool {
    literal.len() <= 200
        && !literal.contains(|c: char| {
            c.is_whitespace() || matches!(c, '*' | '{' | '}' | '$' | '?' | '#' | '\\' | '<' | '>')
        })
        && !literal.contains("://")
        && !literal.starts_with('/')
        && !literal.starts_with('@')
        && !literal.starts_with("node:")
        && literal
            .rsplit_once('.')
            .is_some_and(|(stem, ext)| !stem.is_empty() && DATA_EXTENSIONS.contains(&ext))
}

pub(in crate::import_map) fn push_data_literal(refs: &mut Vec<RawRef>, literal: &str) {
    if is_data_path_literal(literal) {
        push_ref(refs, EdgeKind::DataRef, literal, Vec::new());
    }
}

/// A data-path literal that is also the specifier of an import is already an
/// import edge; drop the duplicate.
pub(in crate::import_map) fn drop_duplicate_data_refs(refs: &mut Vec<RawRef>) {
    let specs: HashSet<String> = refs
        .iter()
        .filter(|reference| reference.kind != EdgeKind::DataRef)
        .map(|reference| reference.spec.clone())
        .collect();
    refs.retain(|reference| {
        reference.kind != EdgeKind::DataRef || !specs.contains(&reference.spec)
    });
}
