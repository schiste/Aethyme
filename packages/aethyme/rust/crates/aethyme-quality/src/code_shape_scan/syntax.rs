//! Tree walking, line marking and complexity.

use std::collections::BTreeSet;
use tree_sitter::Node;

pub(super) fn text<'a>(node: Node<'_>, source: &'a str) -> &'a str {
    node.utf8_text(source.as_bytes()).unwrap_or("")
}

pub(super) fn children(node: Node<'_>) -> Vec<Node<'_>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor).collect()
}

pub(super) fn mark_lines(node: Node<'_>, lines: &mut BTreeSet<usize>) {
    if node.kind() == "comment" || node.start_byte() == node.end_byte() {
        return;
    }
    if node.child_count() == 0 {
        for line in node.start_position().row..=node.end_position().row {
            lines.insert(line);
        }
        return;
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        mark_lines(child, lines);
    }
}

pub(super) fn complexity(node: Node<'_>, source: &str, root: bool) -> usize {
    let kind = node.kind();
    if !root
        && matches!(
            kind,
            "function_declaration"
                | "function_definition"
                | "function_expression"
                | "arrow_function"
                | "method_definition"
                | "lambda"
                | "class_definition"
        )
    {
        return 0;
    }
    let mut count = usize::from(matches!(
        kind,
        "if_statement"
            | "for_statement"
            | "for_in_statement"
            | "while_statement"
            | "do_statement"
            | "elif_clause"
            | "catch_clause"
            | "except_clause"
            | "conditional_expression"
            | "ternary_expression"
            | "case_clause"
            | "for_in_clause"
            | "if_clause"
    ));
    if matches!(kind, "member_expression" | "subscript_expression")
        && children(node)
            .iter()
            .any(|child| child.kind() == "optional_chain")
    {
        count += 1;
    }
    if kind == "case_clause"
        && (text(node, source).trim_start().starts_with("case _:")
            || text(node, source).trim_start().starts_with("case _ if "))
    {
        count = count.saturating_sub(1);
    }
    if matches!(kind, "binary_expression" | "boolean_operator")
        && let Some(operator) = node.child_by_field_name("operator")
    {
        count += usize::from(matches!(
            text(operator, source),
            "&&" | "||" | "??" | "and" | "or"
        ));
    }
    count
        + children(node)
            .into_iter()
            .map(|n| complexity(n, source, false))
            .sum::<usize>()
}
