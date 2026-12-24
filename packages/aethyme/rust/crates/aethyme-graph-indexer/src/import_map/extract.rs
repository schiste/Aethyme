//! Extracting a file's references.

use super::*;

mod javascript;
mod markdown;
mod python;

pub(in crate::import_map) use javascript::JsCollector;
pub(in crate::import_map) use javascript::extract_js;
pub(in crate::import_map) use javascript::first_string_argument;
pub(in crate::import_map) use javascript::string_of;
pub(in crate::import_map) use markdown::extract_markdown;
pub(in crate::import_map) use python::PyCollector;
pub(in crate::import_map) use python::PyStrings;
pub(in crate::import_map) use python::extract_python;

/// [`extract_refs`], and whether the answer is incomplete: a specifier was
/// dropped for its length, or the file was skipped for its bracket nesting.
/// Either way the references of that file read as fewer than it makes, so a
/// caller that must not read "no import" as "clean" treats it as unknown.
pub fn extract_refs_checked(path: &str, lang: Lang, bytes: &[u8]) -> (Vec<RawRef>, bool) {
    DROPPED_LONG_SPEC.with(|dropped| dropped.set(false));
    let skipped_for_nesting = is_nesting_checked(lang) && !nesting_within_limit(bytes);
    let refs = extract_refs(path, lang, bytes);
    let dropped = DROPPED_LONG_SPEC.with(|dropped| dropped.replace(false));
    (refs, dropped || skipped_for_nesting)
}

/// The references one file makes, unresolved.
pub fn extract_refs(path: &str, lang: Lang, bytes: &[u8]) -> Vec<RawRef> {
    if is_nesting_checked(lang) && !nesting_within_limit(bytes) {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(bytes);
    match lang {
        Lang::TypeScript | Lang::JavaScript => extract_js(path, &text),
        Lang::Python => extract_python(&text),
        Lang::Rust => rust_extract::extract_rust(&text),
        Lang::Php => php_extract::extract_php(&text),
        Lang::Markdown => extract_markdown(&text),
        Lang::Unparsed => Vec::new(),
    }
}
