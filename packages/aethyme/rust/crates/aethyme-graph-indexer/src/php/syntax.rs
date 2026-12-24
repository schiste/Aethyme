//! Reading fields of a syntax node.

use super::*;

pub(in crate::php) fn node_range(
    node: Node<'_>,
    line_index: &LineIndex,
) -> Result<SourceRange, LanguageIndexError> {
    let start = line_index.line_at(node.start_byte());
    let end = line_index.line_at(node.end_byte());
    SourceRange::new(start, end).map_err(|e| LanguageIndexError::NodeConstruction {
        message: format!("source range: {e}"),
    })
}

pub(in crate::php) fn field_text(node: Node<'_>, field: &str, content: &str) -> Option<String> {
    node.child_by_field_name(field)
        .and_then(|c| c.utf8_text(content.as_bytes()).ok())
        .map(|s| s.to_string())
}

pub(in crate::php) fn first_named_child_text(node: Node<'_>, content: &str) -> Option<String> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .next()
        .and_then(|c| c.utf8_text(content.as_bytes()).ok())
        .map(|s| s.to_string())
}

pub(in crate::php) fn first_named_child_named(
    node: Node<'_>,
    kind: &str,
    content: &str,
) -> Option<String> {
    let mut cursor = node.walk();
    for c in node.named_children(&mut cursor) {
        if c.kind() == kind {
            return c.utf8_text(content.as_bytes()).ok().map(|s| s.to_string());
        }
    }
    None
}
