//! The public surface a module exports.

use super::{children, text};
use std::collections::BTreeSet;
use tree_sitter::Node;

pub(super) fn export_count(node: Node<'_>, source: &str) -> usize {
    if let Some(clause) = children(node)
        .into_iter()
        .find(|n| n.kind() == "export_clause")
    {
        return children(clause)
            .into_iter()
            .filter(|n| n.kind() == "export_specifier")
            .count();
    }
    if text(node, source)
        .trim_start()
        .starts_with("export default")
    {
        return 1;
    }
    if let Some(declaration) = node.child_by_field_name("declaration") {
        if matches!(
            declaration.kind(),
            "lexical_declaration" | "variable_declaration"
        ) {
            return children(declaration)
                .into_iter()
                .filter(|n| n.kind() == "variable_declarator")
                .count();
        }
        return 1;
    }
    if children(node).iter().any(|n| n.kind() == "string") {
        return 1;
    }
    0
}

// A static __all__ determines the Python public surface. A dynamic __all__
// deliberately falls back to public declarations, as in the original audit.
pub(super) fn python_static_names(node: Node<'_>, source: &str) -> Option<BTreeSet<String>> {
    match node.kind() {
        "list" | "tuple" | "set" => {
            let mut names = BTreeSet::new();
            for item in children(node) {
                if item.kind() != "string" {
                    return None;
                }
                let literal = text(item, source);
                if literal.len() < 2 || !matches!(literal.as_bytes()[0], b'\'' | b'"') {
                    return None;
                }
                names.insert(literal[1..literal.len() - 1].to_string());
            }
            Some(names)
        }
        "binary_operator"
            if node
                .child_by_field_name("operator")
                .map(|n| text(n, source))
                == Some("+") =>
        {
            let mut left = python_static_names(node.child_by_field_name("left")?, source)?;
            left.extend(python_static_names(
                node.child_by_field_name("right")?,
                source,
            )?);
            Some(left)
        }
        _ => None,
    }
}

pub(super) fn python_exports(root: Node<'_>, source: &str) -> Option<BTreeSet<String>> {
    let mut exports = None::<BTreeSet<String>>;
    for statement in children(root) {
        let node = if statement.kind() == "expression_statement" {
            children(statement).into_iter().next().unwrap_or(statement)
        } else {
            statement
        };
        if node.kind() != "assignment" {
            continue;
        }
        let Some(left) = node.child_by_field_name("left") else {
            continue;
        };
        if text(left, source) != "__all__" {
            continue;
        }
        if let Some(names) = node
            .child_by_field_name("right")
            .and_then(|v| python_static_names(v, source))
        {
            exports.get_or_insert_with(BTreeSet::new).extend(names);
        }
    }
    exports
}
