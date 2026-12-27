//! Functions and methods, and whether they are internal.

use super::{SourceMetrics, children, complexity, mark_lines, text};
use std::collections::BTreeSet;
use tree_sitter::Node;

pub(super) fn callable(node: Node<'_>, internal: bool, m: &mut SourceMetrics, source: &str) {
    let Some(body) = node.child_by_field_name("body") else {
        return;
    };
    m.callables += 1;
    m.internal_callables += usize::from(internal);
    let mut body_lines = BTreeSet::new();
    mark_lines(body, &mut body_lines);
    let lines = body_lines.len();
    m.max_callable_lines = m.max_callable_lines.max(lines);
    m.max_cyclomatic_complexity = m
        .max_cyclomatic_complexity
        .max(1 + complexity(body, source, true));
}

pub(super) fn is_private(node: Node<'_>, source: &str, python: bool) -> bool {
    let name = node
        .child_by_field_name("name")
        .map(|n| text(n, source))
        .unwrap_or("");
    if python {
        name.starts_with('_') && !(name.starts_with("__") && name.ends_with("__"))
    } else {
        name.starts_with('#')
            || children(node).iter().any(|n| {
                n.kind() == "accessibility_modifier"
                    && matches!(text(*n, source), "private" | "protected")
            })
    }
}

pub(super) fn class_methods(
    node: Node<'_>,
    source: &str,
    python: bool,
    exported: bool,
    m: &mut SourceMetrics,
) {
    let Some(body) = node.child_by_field_name("body") else {
        return;
    };
    for entry in children(body) {
        let item = if entry.kind() == "decorated_definition" {
            entry.child_by_field_name("definition").unwrap_or(entry)
        } else {
            entry
        };
        if (python && item.kind() == "function_definition")
            || (!python && item.kind() == "method_definition")
        {
            callable(
                item,
                !exported || is_private(item, source, python),
                m,
                source,
            );
        }
    }
}

pub(super) fn variable_functions(
    node: Node<'_>,
    source: &str,
    exported: bool,
    exported_names: &BTreeSet<String>,
    m: &mut SourceMetrics,
) {
    for variable in children(node)
        .into_iter()
        .filter(|n| n.kind() == "variable_declarator")
    {
        if let Some(value) = variable.child_by_field_name("value")
            && matches!(
                value.kind(),
                "arrow_function" | "function_expression" | "generator_function"
            )
        {
            let name = variable
                .child_by_field_name("name")
                .map(|n| text(n, source))
                .unwrap_or("");
            callable(
                value,
                !exported && !exported_names.contains(name),
                m,
                source,
            );
        }
    }
}
