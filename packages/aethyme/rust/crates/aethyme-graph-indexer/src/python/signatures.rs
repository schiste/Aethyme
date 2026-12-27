//! Signatures, ranges and visibility.

use super::*;

pub(in crate::python) fn parameter_signatures(
    params: &ruff_python_ast::Parameters,
) -> Vec<ParameterSignature> {
    let mut out = Vec::new();
    for p in params.iter_non_variadic_params() {
        let name: &str = p.parameter.name.as_str();
        let type_str = p.parameter.annotation.as_ref().map(|_| {
            // We don't render expressions back to source in v1.
            // Carry a placeholder so consumers know an annotation
            // exists. Subsequent commits can use source-text to
            // reproduce the annotation faithfully.
            "<annotated>".into()
        });
        out.push(ParameterSignature {
            name: name.into(),
            type_str,
            default_value: None,
        });
    }
    out
}

pub(in crate::python) fn synthesize_function_signature(
    name: &str,
    parameters: &[ParameterSignature],
    is_async: bool,
) -> String {
    let prefix = if is_async { "async def" } else { "def" };
    let params_str = parameters
        .iter()
        .map(|p| {
            if let Some(ty) = &p.type_str {
                format!("{}: {ty}", p.name)
            } else {
                p.name.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!("{prefix} {name}({params_str})")
}

pub(in crate::python) fn range_to_source_range(
    range: TextRange,
    line_index: &LineIndex,
) -> Result<SourceRange, LanguageIndexError> {
    let start = line_index.line_at(u32::from(range.start()) as usize);
    let end = line_index.line_at(u32::from(range.end()) as usize);
    SourceRange::new(start, end).map_err(|e| LanguageIndexError::NodeConstruction {
        message: format!("source range: {e}"),
    })
}

pub(in crate::python) fn visibility_from_name(name: &str) -> Visibility {
    // Python convention:
    // - `__name__` (dunder) = special builtin-style; treat as Public
    // - `_name` (single leading underscore) = "internal by
    //   convention" → Private in our schema
    // - everything else = Public
    if name.starts_with("__") && name.ends_with("__") {
        Visibility::Public
    } else if name.starts_with('_') {
        Visibility::Private
    } else {
        Visibility::Public
    }
}
