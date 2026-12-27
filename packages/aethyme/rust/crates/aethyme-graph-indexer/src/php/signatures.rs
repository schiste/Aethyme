//! Signatures and method modifiers.

use super::*;

pub(in crate::php) fn synthesize_function_signature(
    name: &str,
    parameters: &[ParameterSignature],
) -> String {
    let params_str = parameters
        .iter()
        .map(|p| {
            if let Some(ty) = &p.type_str {
                format!("{} {}", ty, p.name)
            } else {
                p.name.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!("function {name}({params_str})")
}

pub(in crate::php) fn synthesize_method_signature(
    name: &str,
    parameters: &[ParameterSignature],
    visibility: Visibility,
    is_static: bool,
) -> String {
    let base = synthesize_function_signature(name, parameters);
    if is_static {
        format!("{} static {base}", visibility.name())
    } else {
        format!("{} {base}", visibility.name())
    }
}

pub(in crate::php) fn php_method_visibility(node: Node<'_>, content: &str) -> Visibility {
    // Method visibility lives in a "visibility_modifier" child of
    // the method_declaration. Check for "public" / "protected" /
    // "private" by source-text inspection — simpler than navigating
    // the typed modifier nodes and version-stable.
    let text = node_text(node, content);
    if text.contains("private ") {
        Visibility::Private
    } else if text.contains("protected ") {
        Visibility::Protected
    } else {
        // PHP defaults to public when no visibility keyword is present.
        Visibility::Public
    }
}

pub(in crate::php) fn php_method_is_static(node: Node<'_>, content: &str) -> bool {
    node_text(node, content).contains("static ")
}
