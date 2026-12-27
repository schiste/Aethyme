//! Function and method nodes.

use super::*;

// ─── Builders ────────────────────────────────────────────────────────

pub(in crate::php) fn build_function(
    node: Node<'_>,
    content: &str,
    repo: &str,
    source_path: &str,
    line_index: &LineIndex,
    is_top_level: bool,
) -> Result<Option<SchemaFunction>, LanguageIndexError> {
    let Some(name) = field_text(node, "name", content) else {
        return Ok(None);
    };
    let parameters = parameter_signatures(node, content);
    let signature = synthesize_function_signature(&name, &parameters);
    let source_range = node_range(node, line_index)?;
    let visibility = Visibility::Public; // PHP top-level functions are always public
    SchemaFunction::new(
        repo,
        source_path,
        &name,
        &signature,
        parameters,
        None,
        source_range,
        visibility,
        is_top_level,
    )
    .map(Some)
    .map_err(node_construction_err)
}

pub(in crate::php) fn build_method(
    node: Node<'_>,
    content: &str,
    repo: &str,
    source_path: &str,
    receiver_type: NodeId,
    line_index: &LineIndex,
) -> Result<Option<Method>, LanguageIndexError> {
    let Some(name) = field_text(node, "name", content) else {
        return Ok(None);
    };
    let parameters = parameter_signatures(node, content);
    let source_range = node_range(node, line_index)?;
    let visibility = php_method_visibility(node, content);
    let is_static = php_method_is_static(node, content);
    let signature = synthesize_method_signature(&name, &parameters, visibility, is_static);
    // PHP methods are virtual by default unless declared `final`.
    let is_virtual = !node_text(node, content).contains("final ");
    Method::new(
        repo,
        source_path,
        &name,
        &signature,
        parameters,
        None,
        source_range,
        visibility,
        receiver_type,
        is_static,
        is_virtual,
    )
    .map(Some)
    .map_err(node_construction_err)
}

// ─── Helpers ─────────────────────────────────────────────────────────

fn parameter_signatures(function_or_method: Node<'_>, content: &str) -> Vec<ParameterSignature> {
    let mut out = Vec::new();
    let Some(params) = function_or_method.child_by_field_name("parameters") else {
        return out;
    };
    let mut cursor = params.walk();
    for p in params.named_children(&mut cursor) {
        // Parameter kinds in tree-sitter-php include
        // simple_parameter, variadic_parameter, property_promotion.
        if matches!(
            p.kind(),
            "simple_parameter" | "variadic_parameter" | "property_promotion_parameter"
        ) {
            // Name is under field "name" or appears as a
            // variable_name child node ($foo).
            let name = field_text(p, "name", content)
                .or_else(|| first_named_child_named(p, "variable_name", content))
                .unwrap_or_else(|| "<unnamed>".to_string());
            let type_str = field_text(p, "type", content).map(Into::into);
            out.push(ParameterSignature {
                name: name.into(),
                type_str,
                default_value: None,
            });
        }
    }
    out
}
