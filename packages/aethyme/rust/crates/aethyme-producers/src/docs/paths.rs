//! Which paths are documentation, and in which format.

use aethyme_graph_schema::NonCodeFormat;

/// Classify a path as a documentation file, returning the parsing
/// format if accepted, or `None` if rejected.
///
/// Mirrors the engine's `passes/structure.rs` precedence:
/// generated → cache → doc. The format mapping picks the *parser
/// class* the caller should reach for; see the module-level
/// format-mapping table for the full policy.
pub(super) fn classify_doc(path: &str) -> Option<NonCodeFormat> {
    let lower = path.to_ascii_lowercase();

    // 1. Generated — engine's `is_generated`. Must come first so
    // `docs/generated-api.md` lands in neither overlay.
    if lower.contains("generated") || lower.ends_with(".min.js") || lower.ends_with(".lock") {
        return None;
    }

    // 2. Cache — engine's first branch in `classify_file`.
    if lower.contains("__pycache__")
        || lower.contains(".pytest_cache")
        || lower.contains(".mypy_cache")
    {
        return None;
    }

    // 3. Doc — engine's second branch. This is the exact set the
    // configs producer *rejects* at its own step 3. `None` here
    // means the path is neither generated/cache nor a doc.
    format_for_doc_path(&lower)
}

/// Map a path to its doc parser class, or `None` if it is not a
/// documentation file.
///
/// Extension checks are ordered most-specific to least: `.md`/`.mdx`
/// before the bare-`readme` fallback so `readme.md` routes to
/// `Markdown` (matched by `.md`) rather than `Plain`.
fn format_for_doc_path(lower_path: &str) -> Option<NonCodeFormat> {
    if lower_path.ends_with(".md") || lower_path.ends_with(".mdx") {
        return Some(NonCodeFormat::Markdown);
    }
    if lower_path.ends_with(".rst") {
        return Some(NonCodeFormat::Other("rst".into()));
    }
    // Bare `README` (or any path ending in those 6 chars without a
    // recognized markup extension). The engine's `ends_with("readme")`
    // branch accepts it as a Doc; we have no structured grammar to
    // name, so it is Plain.
    if lower_path.ends_with("readme") {
        return Some(NonCodeFormat::Plain);
    }
    None
}
