//! Path classification.

pub(in crate::graph) fn is_code_like_path(path: &str) -> bool {
    path.ends_with(".py")
        || path.ends_with(".rs")
        || path.ends_with(".ts")
        || path.ends_with(".tsx")
        || path.ends_with(".js")
        || path.ends_with(".jsx")
        || path.ends_with(".gd")
        || path.ends_with(".go")
}

pub(in crate::graph) fn is_doc_like_path(path: &str) -> bool {
    path.ends_with(".md")
        || path.ends_with(".mdx")
        || path.contains("documentation/")
        || path.contains("/docs/")
}
