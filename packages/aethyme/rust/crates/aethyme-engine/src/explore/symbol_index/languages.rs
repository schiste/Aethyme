//! Refreshing the last-use time of a cache file.

use super::*;

pub(super) fn registry() -> &'static LanguageRegistry {
    static REGISTRY: OnceLock<LanguageRegistry> = OnceLock::new();
    REGISTRY.get_or_init(default_registry)
}

/// The indexer language that parses `path`, if any. JavaScript is parsed by
/// the TypeScript indexer, which selects its source type from the extension.
pub(super) fn parser_language(path: &str) -> Option<&'static str> {
    let extension = path.rsplit_once('.')?.1.to_ascii_lowercase();
    match extension.as_str() {
        "py" | "pyi" => Some("python"),
        "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "mts" | "cts" => Some("typescript"),
        "rs" => Some("rust"),
        "php" => Some("php"),
        _ => None,
    }
}

pub(in crate::explore) fn supports(path: &str) -> bool {
    parser_language(path).is_some() || super::super::path_role::classify(path).is_code
}
