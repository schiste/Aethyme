//! Function, method and class nodes.

use super::*;

// ─── Builders ────────────────────────────────────────────────────────

pub(in crate::typescript) fn build_function(
    repo: &str,
    source_path: &str,
    f: &OxcFunction,
    line_index: &LineIndex,
    is_top_level: bool,
) -> Result<Option<SchemaFunction>, LanguageIndexError> {
    // Anonymous functions (no id) at the top level are unusual but
    // legal in TS (e.g. export default function() {}). Skip them —
    // they don't have an addressable name.
    let Some(id) = &f.id else {
        return Ok(None);
    };
    let name = id.name.as_str();
    let parameters = parameter_signatures_for_function(f);
    let signature = synthesize_function_signature(name, &parameters, f.r#async);
    let source_range = span_to_source_range(f.span, line_index)?;
    let visibility = Visibility::Public;
    let function = SchemaFunction::new(
        repo,
        source_path,
        name,
        &signature,
        parameters,
        None,
        source_range,
        visibility,
        is_top_level,
    )
    .map_err(node_construction_err)?;
    Ok(Some(function))
}

// 8 args is over clippy's default 7-arg limit. Allowed here because
// every arg is load-bearing for the Method node's construction
// invariants — collapsing them into a struct just to satisfy the
// lint would obscure the call site without removing any actual
// state.
#[allow(clippy::too_many_arguments)]
pub(in crate::typescript) fn build_method(
    repo: &str,
    source_path: &str,
    name: &str,
    value: &OxcFunction,
    is_static: bool,
    receiver_type: NodeId,
    line_index: &LineIndex,
    method_span: Span,
) -> Result<Method, LanguageIndexError> {
    let parameters = parameter_signatures_for_function(value);
    let signature = synthesize_function_signature(name, &parameters, value.r#async);
    let source_range = span_to_source_range(method_span, line_index)?;
    let visibility = Visibility::Public;
    // TypeScript methods are conventionally overridable in subclasses
    // unless marked otherwise; we keep them virtual unless they're
    // static.
    let is_virtual = !is_static;
    Method::new(
        repo,
        source_path,
        name,
        &signature,
        parameters,
        None,
        source_range,
        visibility,
        receiver_type,
        is_static,
        is_virtual,
    )
    .map_err(node_construction_err)
}

pub(in crate::typescript) fn build_class(
    repo: &str,
    source_path: &str,
    c: &Class,
    line_index: &LineIndex,
) -> Result<Option<SchemaClass>, LanguageIndexError> {
    let Some(id) = &c.id else {
        return Ok(None); // anonymous class declarations are skipped in v1
    };
    let source_range = span_to_source_range(c.span, line_index)?;
    SchemaClass::new(
        repo,
        source_path,
        id.name.as_str(),
        source_range,
        Visibility::Public,
    )
    .map(Some)
    .map_err(node_construction_err)
}
