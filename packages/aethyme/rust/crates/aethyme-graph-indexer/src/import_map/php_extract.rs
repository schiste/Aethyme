//! References of one PHP file: `use` imports (classes, functions, constants),
//! classes used in code (`new`, static calls, `instanceof`, type hints,
//! `catch`, `extends`, `implements`, trait `use`), and constant
//! `require`/`include` paths.
//!
//! Class names are qualified against the file's namespace and `use` aliases,
//! so a reference is a fully qualified name for the PSR-4 maps to resolve.
//! `RawRef::names` is [`INCLUDE`] for a file path, [`FUNCTION`] or [`CONST`]
//! for a `use function`/`use const`, and empty for a class. An include whose
//! path is computed at run time, or a `new` of a class held in a variable,
//! cannot be followed: the file is marked incomplete. So is a static scope or
//! `instanceof` class that is an expression, and a class string that is not a
//! literal; see `php_dynamic`.

use std::collections::HashMap;

use aethyme_graph_storage::main_graph::{EdgeKind, RawRef};
use tree_sitter::{Node, Parser};

use super::php_dynamic::{dynamic_scope, string_class_refs};
use super::php_include::constant_path;
use super::php_names::{qualify, used_class};
use super::{note_incomplete, push_ref};

/// Marks a reference as a file path, not a class name.
pub(super) const INCLUDE: &str = "include";
pub(super) const FUNCTION: &str = "function";
pub(super) const CONST: &str = "const";

pub(super) fn extract_php(text: &str) -> Vec<RawRef> {
    let mut parser = Parser::new();
    let language: tree_sitter::Language = tree_sitter_php::LANGUAGE_PHP.into();
    if parser.set_language(&language).is_err() {
        return Vec::new();
    }
    let Some(tree) = parser.parse(text, None) else {
        note_incomplete();
        return Vec::new();
    };
    // Gather what matters with a stack of our own, then read it in document
    // order: a namespace or `use` applies to what follows it.
    let mut found: Vec<Node<'_>> = Vec::new();
    let mut pending = vec![tree.root_node()];
    while let Some(node) = pending.pop() {
        if matches!(
            node.kind(),
            "namespace_definition"
                | "namespace_use_declaration"
                | "include_expression"
                | "include_once_expression"
                | "require_expression"
                | "require_once_expression"
                | "name"
                | "qualified_name"
                | "object_creation_expression"
                | "scoped_call_expression"
                | "class_constant_access_expression"
                | "scoped_property_access_expression"
                | "binary_expression"
                | "function_call_expression"
        ) {
            found.push(node);
        }
        let mut cursor = node.walk();
        pending.extend(node.named_children(&mut cursor));
    }
    found.sort_by_key(|node| node.start_byte());
    let mut refs = Vec::new();
    let (mut namespace, mut namespace_end) = (String::new(), 0_usize);
    let mut aliases: HashMap<String, String> = HashMap::new();
    for node in found {
        if node.start_byte() >= namespace_end && !namespace.is_empty() {
            namespace.clear();
        }
        let of = |node: Node<'_>| node.utf8_text(text.as_bytes()).unwrap_or("").to_string();
        match node.kind() {
            "namespace_definition" => {
                namespace = node
                    .child_by_field_name("name")
                    .or_else(|| {
                        let mut c = node.walk();
                        node.named_children(&mut c)
                            .find(|n| n.kind() == "namespace_name")
                    })
                    .map(of)
                    .unwrap_or_default();
                let braced = node.child_by_field_name("body").is_some();
                namespace_end = if braced { node.end_byte() } else { usize::MAX };
            }
            "namespace_use_declaration" => {
                for (alias, class, marker) in use_clauses(node, text) {
                    if marker.is_empty() {
                        aliases.insert(alias.to_ascii_lowercase(), class.clone());
                    }
                    push_ref(
                        &mut refs,
                        EdgeKind::Import,
                        &class,
                        marker.iter().map(|m| (*m).to_string()).collect(),
                    );
                }
            }
            "object_creation_expression" => {
                let variable = node.named_child(0).is_some_and(|first| {
                    matches!(first.kind(), "variable_name" | "parenthesized_expression")
                });
                if variable {
                    note_incomplete();
                }
                string_class_refs(node, text, &mut refs);
            }
            "function_call_expression" => string_class_refs(node, text, &mut refs),
            "scoped_call_expression"
            | "class_constant_access_expression"
            | "scoped_property_access_expression"
            | "binary_expression" => {
                if dynamic_scope(node, text) {
                    note_incomplete();
                }
            }
            "name" | "qualified_name" => {
                if let Some(class) = used_class(node, text) {
                    let full = qualify(&class, &namespace, &aliases);
                    push_ref(&mut refs, EdgeKind::Import, &full, Vec::new());
                }
            }
            _ => match node.named_child(0).and_then(|n| constant_path(n, text)) {
                Some(path) => push_ref(&mut refs, EdgeKind::Import, &path, vec![INCLUDE.into()]),
                None => note_incomplete(),
            },
        }
    }
    refs
}

/// `(alias, fully qualified name, marker)` of each clause of a `use`; the
/// marker is [`FUNCTION`], [`CONST`] or empty for a class.
fn use_clauses(declaration: Node<'_>, text: &str) -> Vec<(String, String, Vec<&'static str>)> {
    let of = |node: Node<'_>| node.utf8_text(text.as_bytes()).unwrap_or("").to_string();
    let kind_of = |node: Node<'_>| match node.child_by_field_name("type").map(&of).as_deref() {
        Some("function") => vec![FUNCTION],
        Some("const") => vec![CONST],
        _ => Vec::new(),
    };
    let declared = kind_of(declaration);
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
    let mut found = Vec::new();
    for clause in clauses {
        let mut inner = clause.walk();
        let name = clause
            .named_children(&mut inner)
            .find(|c| matches!(c.kind(), "name" | "qualified_name"))
            .map(of);
        let Some(name) = name else { continue };
        let full = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}\\{name}")
        };
        let full = full.trim_start_matches('\\').to_string();
        let alias = clause
            .child_by_field_name("alias")
            .map(of)
            .unwrap_or_else(|| name.rsplit('\\').next().unwrap_or(&name).to_string());
        let own = kind_of(clause);
        found.push((
            alias,
            full,
            if own.is_empty() {
                declared.clone()
            } else {
                own
            },
        ));
    }
    found
}
