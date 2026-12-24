//! Source types, ranges and diagnostics.

use super::*;

pub(in crate::typescript) fn span_to_source_range(
    span: Span,
    line_index: &LineIndex,
) -> Result<SourceRange, LanguageIndexError> {
    let start = line_index.line_at(span.start as usize);
    let end = line_index.line_at(span.end as usize);
    SourceRange::new(start, end).map_err(|e| LanguageIndexError::NodeConstruction {
        message: format!("source range: {e}"),
    })
}

pub(in crate::typescript) fn source_type_for(source_path: &str) -> OxcSourceType {
    // Default to a TS module unless the extension says otherwise.
    let lower = source_path.to_ascii_lowercase();
    let mut st = OxcSourceType::default().with_typescript(true);
    if lower.ends_with(".tsx") || lower.ends_with(".jsx") {
        st = st.with_jsx(true);
    }
    if lower.ends_with(".cjs") {
        st = st.with_script(true);
    }
    st
}

pub(in crate::typescript) fn format_diagnostics<D: std::fmt::Display>(diagnostics: &[D]) -> String {
    // Concatenate a few diagnostic messages. We accept any Display
    // type so we don't take a dep on oxc_diagnostics just to name
    // the concrete type — OxcDiagnostic implements Display and
    // that's all we need here.
    diagnostics
        .iter()
        .take(3)
        .map(|d| format!("{d}"))
        .collect::<Vec<_>>()
        .join("; ")
}
