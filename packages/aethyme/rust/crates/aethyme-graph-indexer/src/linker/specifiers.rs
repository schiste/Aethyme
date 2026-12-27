//! Reading import specifiers and module paths.

/// The language whose import rules a source file follows. Names are only
/// ever matched within one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::linker) enum Language {
    Python,
    Rust,
    Php,
    Script,
    Other,
}

impl Language {
    pub(in crate::linker) fn of(source_path: &str) -> Self {
        match source_path.rsplit_once('.').map(|(_, extension)| extension) {
            Some("py" | "pyi") => Language::Python,
            Some("rs") => Language::Rust,
            Some("php") => Language::Php,
            Some("ts" | "tsx" | "mts" | "cts" | "js" | "jsx" | "mjs" | "cjs") => Language::Script,
            _ => Language::Other,
        }
    }
}

pub(in crate::linker) fn is_relative_module_specifier(specifier: &str) -> bool {
    specifier.starts_with("./") || specifier.starts_with("../")
}

/// Resolve a TypeScript-style relative module path lexically against the
/// importing file, rejecting paths that escape the repository root.
pub(in crate::linker) fn normalize_relative_module_path(
    source_path: &str,
    specifier: &str,
) -> Option<String> {
    if !is_relative_module_specifier(specifier) || specifier.contains('\\') {
        return None;
    }

    let parent = source_path
        .rsplit_once('/')
        .map_or("", |(parent, _)| parent);
    let mut components: Vec<&str> = parent.split('/').filter(|part| !part.is_empty()).collect();
    for component in specifier.split('/') {
        match component {
            "" | "." => {}
            ".." => {
                components.pop()?;
            }
            part => components.push(part),
        }
    }
    (!components.is_empty()).then(|| components.join("/"))
}

/// Split an import path into `(module_part, symbol_part)` at the last
/// separator.
///
/// Language indexers emit the source language's own separator: `.` for
/// Python (`from util import helper` → `util.helper`), `::` for Rust
/// (`use crate::store::helper` → `crate::store::helper`). Splitting only
/// on `.` meant every Rust path fell through to the whole-string case,
/// where `module_part` is empty and the `(module, symbol)` fast path can
/// never match — so Rust imports resolved only via the name-only
/// fallback, or not at all when a name was ambiguous.
///
/// TypeScript relative imports preserve the relative module path and use
/// `::` to separate the imported symbol.
pub(in crate::linker) fn split_import_path(import_path: &str) -> (&str, &str) {
    // `::` is checked first: `crate::store::helper` also contains `.`
    // nowhere, but a mixed path like `a::b.c` must split on the last
    // separator of either kind, whichever comes last.
    let dotted = import_path.rfind('.');
    let scoped = import_path.rfind("::");
    let (module_part, rest) = match (dotted, scoped) {
        (Some(dot), Some(double_colon)) if double_colon > dot => import_path.split_at(double_colon),
        (Some(dot), _) => import_path.split_at(dot),
        (None, Some(double_colon)) => import_path.split_at(double_colon),
        (None, None) => ("", import_path),
    };
    // `split_at` leaves the separator on the front of the symbol part;
    // strip it so `util.helper` yields the symbol `helper`, not `.helper`.
    let symbol_part = rest
        .strip_prefix("::")
        .or_else(|| rest.strip_prefix('.'))
        .unwrap_or(rest);
    (module_part, symbol_part)
}
