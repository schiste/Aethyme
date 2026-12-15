//! References of one PHP file: `use` imports and constant `require`/`include`
//! paths. A `use Foo\Bar;` becomes the reference `Foo\Bar` (a group
//! `use Foo\{A, B}` one per member); an include becomes its path, relative to
//! the including file, with [`INCLUDE`] in `RawRef::names`. A path computed at
//! run time is not a reference.

use aethyme_graph_storage::main_graph::{EdgeKind, RawRef};
use tree_sitter::{Node, Parser};

use super::php_include::constant_path;
use super::push_ref;

/// Marks a reference as a file path, not a class name.
pub(super) const INCLUDE: &str = "include";

pub(super) fn extract_php(text: &str) -> Vec<RawRef> {
    let mut parser = Parser::new();
    let language: tree_sitter::Language = tree_sitter_php::LANGUAGE_PHP.into();
    if parser.set_language(&language).is_err() {
        return Vec::new();
    }
    let Some(tree) = parser.parse(text, None) else {
        return Vec::new();
    };
    let mut refs = Vec::new();
    let mut pending = vec![tree.root_node()];
    while let Some(node) = pending.pop() {
        match node.kind() {
            "namespace_use_declaration" => {
                for class in use_paths(node, text) {
                    push_ref(&mut refs, EdgeKind::Import, &class, Vec::new());
                }
            }
            "include_expression"
            | "include_once_expression"
            | "require_expression"
            | "require_once_expression" => {
                if let Some(path) = node.named_child(0).and_then(|n| constant_path(n, text)) {
                    push_ref(&mut refs, EdgeKind::Import, &path, vec![INCLUDE.into()]);
                }
            }
            _ => {}
        }
        let mut cursor = node.walk();
        pending.extend(node.named_children(&mut cursor));
    }
    refs
}

/// The class names a `use` declaration imports, without a leading `\`.
/// `use function` and `use const` import no class.
fn use_paths(declaration: Node<'_>, text: &str) -> Vec<String> {
    let of = |node: Node<'_>| node.utf8_text(text.as_bytes()).unwrap_or("").to_string();
    if declaration.child_by_field_name("type").is_some() {
        return Vec::new();
    }
    let mut prefix = String::new();
    let mut clauses: Vec<Node<'_>> = Vec::new();
    let mut cursor = declaration.walk();
    for child in declaration.named_children(&mut cursor) {
        match child.kind() {
            "namespace_name" => prefix = of(child),
            "namespace_use_clause" => clauses.push(child),
            "namespace_use_group" => {
                let mut inner = child.walk();
                clauses.extend(
                    child
                        .named_children(&mut inner)
                        .filter(|c| c.kind() == "namespace_use_clause"),
                );
            }
            _ => {}
        }
    }
    let mut paths = Vec::new();
    for clause in clauses {
        if clause.child_by_field_name("type").is_some() {
            continue;
        }
        let mut inner = clause.walk();
        let name = clause
            .named_children(&mut inner)
            .find(|c| matches!(c.kind(), "name" | "qualified_name"))
            .map(of);
        if let Some(name) = name {
            let full = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}\\{name}")
            };
            paths.push(full.trim_start_matches('\\').to_string());
        }
    }
    paths
}
