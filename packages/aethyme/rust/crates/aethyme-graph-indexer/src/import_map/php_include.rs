//! The path a PHP `require`/`include` argument names, when it is a constant.

use tree_sitter::Node;

/// The constant value of `node` as a path: a string literal, `__DIR__`
/// (spelled `.`), `dirname(__FILE__)`, `dirname(__DIR__[, n])` and `.`
/// concatenations of those. `None` for anything computed at run time.
pub(super) fn constant_path(node: Node<'_>, text: &str) -> Option<String> {
    let source = node.utf8_text(text.as_bytes()).ok()?;
    match node.kind() {
        "string" | "encapsed_string" => {
            let inner = source.get(1..source.len().checked_sub(1)?)?;
            let dynamic = node.kind() == "encapsed_string" && inner.contains(['$', '{']);
            (!dynamic && source.len() >= 2).then(|| inner.to_string())
        }
        "parenthesized_expression" => constant_path(node.named_child(0)?, text),
        "binary_expression" => {
            let operator = node.child_by_field_name("operator")?;
            if operator.utf8_text(text.as_bytes()).ok()? != "." {
                return None;
            }
            let left = constant_path(node.child_by_field_name("left")?, text)?;
            let right = constant_path(node.child_by_field_name("right")?, text)?;
            Some(format!("{left}{right}"))
        }
        _ => {
            let compact: String = source.split_whitespace().collect();
            match compact.as_str() {
                "__DIR__" | "dirname(__FILE__)" => Some(".".into()),
                "dirname(__DIR__)" => Some("..".into()),
                other => {
                    let levels = other.strip_prefix("dirname(__DIR__,")?.strip_suffix(')')?;
                    let levels: usize = levels.parse().ok().filter(|n| (1..=16).contains(n))?;
                    Some(vec![".."; levels].join("/"))
                }
            }
        }
    }
}
