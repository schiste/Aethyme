//! Building the graph.

use super::*;

pub(super) fn optional_language(language: &str) -> Option<String> {
    if language == "unknown" {
        None
    } else {
        Some(language.to_string())
    }
}

pub(super) fn non_code_format_label(format: &NonCodeFormat) -> &'static str {
    match format {
        NonCodeFormat::Markdown => "markdown",
        NonCodeFormat::Yaml => "yaml",
        NonCodeFormat::Json => "json",
        NonCodeFormat::Toml => "toml",
        NonCodeFormat::Plain => "plain",
        NonCodeFormat::Other(_) => "other",
    }
}

pub(super) fn leaf_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

pub(super) fn is_generated(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.contains("generated") || lower.ends_with(".min.js") || lower.ends_with(".lock")
}
