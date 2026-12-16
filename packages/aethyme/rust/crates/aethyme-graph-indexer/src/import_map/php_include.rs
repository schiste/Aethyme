//! The path a PHP `require`/`include` argument names, when it is a constant.

use tree_sitter::Node;

/// The constant value of `node` as a path: a string literal, `__DIR__`
/// (spelled `.`), `dirname(__FILE__)`, `dirname(__DIR__[, n])` and `.`
/// concatenations of those. `None` for anything computed at run time. The
/// concatenation is walked with its own stack: a long chain nests as deeply
/// as it is long.
pub(super) fn constant_path(node: Node<'_>, text: &str) -> Option<String> {
    let mut value = String::new();
    let mut pending = vec![node];
    while let Some(node) = pending.pop() {
        let source = node.utf8_text(text.as_bytes()).ok()?;
        match node.kind() {
            "string" | "encapsed_string" => {
                let inner = source.get(1..source.len().checked_sub(1)?)?;
                if source.len() < 2
                    || (node.kind() == "encapsed_string" && inner.contains(['$', '{']))
                {
                    return None;
                }
                value.push_str(inner);
            }
            "parenthesized_expression" => pending.push(node.named_child(0)?),
            "binary_expression" => {
                let operator = node.child_by_field_name("operator")?;
                if operator.utf8_text(text.as_bytes()).ok()? != "." {
                    return None;
                }
                pending.push(node.child_by_field_name("right")?);
                pending.push(node.child_by_field_name("left")?);
            }
            _ => {
                let compact: String = source.split_whitespace().collect();
                match compact.as_str() {
                    "__DIR__" | "dirname(__FILE__)" => value.push('.'),
                    "dirname(__DIR__)" => value.push_str(".."),
                    other => {
                        let levels = other.strip_prefix("dirname(__DIR__,")?.strip_suffix(')')?;
                        let levels: usize = levels.parse().ok().filter(|n| (1..=16).contains(n))?;
                        value.push_str(&vec![".."; levels].join("/"));
                    }
                }
            }
        }
    }
    Some(value)
}
