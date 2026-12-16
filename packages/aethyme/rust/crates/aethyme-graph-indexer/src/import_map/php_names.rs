//! Class names written in PHP code, qualified the way PHP would: against the
//! current namespace and the `use` aliases of the file.

use std::collections::HashMap;

use tree_sitter::Node;

/// Names that are types of the language, not classes of the repository.
const BUILTIN: [&str; 17] = [
    "int", "float", "string", "bool", "array", "callable", "iterable", "object", "mixed", "void",
    "null", "never", "false", "true", "self", "static", "parent",
];

/// The class a `name` or `qualified_name` node uses, when its place in the
/// tree is one that names a class.
pub(super) fn used_class(node: Node<'_>, text: &str) -> Option<String> {
    let parent = node.parent()?;
    let is_scope = |field: &str| {
        parent
            .child_by_field_name(field)
            .is_some_and(|scope| scope.id() == node.id())
    };
    let names_a_class = match parent.kind() {
        "object_creation_expression"
        | "named_type"
        | "base_clause"
        | "class_interface_clause"
        | "use_declaration"
        | "attribute"
        | "type_list" => true,
        "scoped_call_expression"
        | "class_constant_access_expression"
        | "scoped_property_access_expression" => {
            is_scope("scope")
                || parent
                    .named_child(0)
                    .is_some_and(|first| first.id() == node.id())
        }
        "binary_expression" => {
            is_scope("right")
                && parent
                    .child_by_field_name("operator")
                    .and_then(|operator| operator.utf8_text(text.as_bytes()).ok())
                    == Some("instanceof")
        }
        _ => false,
    };
    let name = node.utf8_text(text.as_bytes()).ok()?;
    (names_a_class && !BUILTIN.contains(&name.to_ascii_lowercase().as_str()))
        .then(|| name.to_string())
}

/// `name` as the fully qualified class name PHP resolves it to.
pub(super) fn qualify(name: &str, namespace: &str, aliases: &HashMap<String, String>) -> String {
    if let Some(absolute) = name.strip_prefix('\\') {
        return absolute.to_string();
    }
    let (first, rest) = name
        .split_once('\\')
        .map_or((name, None), |(a, b)| (a, Some(b)));
    if first.eq_ignore_ascii_case("namespace") {
        return join_name(namespace, rest.unwrap_or(""));
    }
    if let Some(full) = aliases.get(&first.to_ascii_lowercase()) {
        return rest.map_or_else(|| full.clone(), |rest| format!("{full}\\{rest}"));
    }
    join_name(namespace, name)
}

fn join_name(namespace: &str, name: &str) -> String {
    match (namespace.is_empty(), name.is_empty()) {
        (_, true) => namespace.to_string(),
        (true, false) => name.to_string(),
        (false, false) => format!("{namespace}\\{name}"),
    }
}
