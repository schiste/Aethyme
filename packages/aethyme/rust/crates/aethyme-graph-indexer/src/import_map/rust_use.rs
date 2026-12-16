//! `use` declarations and attributes of a Rust file: `#[path]`, and the paths
//! that other attributes name.

use aethyme_graph_storage::main_graph::{EdgeKind, RawRef};
use ra_ap_syntax::ast::{self, HasName, HasVisibility};
use ra_ap_syntax::{AstNode, NodeOrToken, SyntaxKind};

use super::push_ref;
use super::rust_extract::{ALIAS, EXPR, GLOB};
use super::rust_paths::{may_be_module, path_ref, token_paths};

/// Attributes the compiler and its tools define; no path in them is an import.
/// `derive` is not listed: a std trait there is a single segment, which names
/// no module, and a path trait is a reference like any other.
const TOOL_ATTRS: [&str; 16] = [
    "cfg",
    "cfg_attr",
    "allow",
    "warn",
    "deny",
    "forbid",
    "expect",
    "doc",
    "inline",
    "must_use",
    "test",
    "deprecated",
    "repr",
    "path",
    "rustfmt",
    "clippy",
];

/// The paths an attribute names: its own path (`#[crate::attr]`), paths in its
/// token tree (`#[derive(crate::Foo)]`) and string literals that are whole
/// paths (`#[serde(with = "crate::x")]`).
pub(super) fn attr_refs(attr: &ast::Attr, context: &[String], refs: &mut Vec<RawRef>) {
    let Some(path) = attr.syntax().descendants().find_map(ast::Path::cast) else {
        return;
    };
    let first = path
        .segments()
        .next()
        .map(|segment| segment.syntax().text().to_string());
    if first.is_some_and(|name| TOOL_ATTRS.contains(&name.as_str())) {
        return;
    }
    path_ref(&path, context, refs);
    for element in attr.syntax().descendants_with_tokens() {
        match element {
            NodeOrToken::Node(node)
                if ast::TokenTree::can_cast(node.kind())
                    && !node
                        .parent()
                        .is_some_and(|up| ast::TokenTree::can_cast(up.kind())) =>
            {
                token_paths(&node, context, refs);
            }
            NodeOrToken::Token(token) if token.kind() == SyntaxKind::STRING => {
                let text = token.text().trim_matches('"');
                let segments: Vec<&str> = text.split("::").collect();
                let named = segments.iter().all(|part| {
                    part.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                        && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                });
                if segments.len() >= 2 && named && may_be_module(segments[0]) {
                    let mut names = context.to_vec();
                    names.push(EXPR.to_string());
                    push_ref(refs, EdgeKind::Import, text, names);
                }
            }
            _ => {}
        }
    }
}

/// One reference per leaf of a `use`; `names` is the inline context, then
/// `as:<alias>` for a rename and `glob` for `::*`.
pub(super) fn use_refs(item: &ast::Use, context: &[String], refs: &mut Vec<RawRef>) {
    let kind = if item.visibility().is_some() {
        EdgeKind::Reexport
    } else {
        EdgeKind::Import
    };
    let Some(tree) = item.use_tree() else {
        return;
    };
    let mut leaves = Vec::new();
    leaves_of(&tree, "", &mut leaves);
    for (path, glob, alias) in leaves {
        let mut names = context.to_vec();
        names.extend(alias.map(|alias| format!("{ALIAS}{alias}")));
        names.extend(glob.then(|| GLOB.to_string()));
        push_ref(refs, kind, &path, names);
    }
}

/// Every leaf path of a use tree, with `{self}` folded into its prefix.
fn leaves_of(tree: &ast::UseTree, prefix: &str, out: &mut Vec<(String, bool, Option<String>)>) {
    let own: String = tree
        .path()
        .map(|path| path.syntax().text().to_string())
        .unwrap_or_default()
        .split_whitespace()
        .collect();
    let joined = match (prefix.is_empty(), own.is_empty()) {
        (_, true) => prefix.to_string(),
        (true, false) => own,
        (false, false) => format!("{prefix}::{own}"),
    };
    if let Some(list) = tree.use_tree_list() {
        for child in list.use_trees() {
            leaves_of(&child, &joined, out);
        }
        return;
    }
    let leaf = joined.strip_suffix("::self").unwrap_or(&joined);
    if leaf.is_empty() {
        return;
    }
    let alias = tree
        .rename()
        .and_then(|rename| rename.name())
        .map(|name| name.text().to_string());
    out.push((leaf.to_string(), tree.star_token().is_some(), alias));
}

/// The value of a `#[path = "..."]` attribute, from its source text.
pub(super) fn path_attr(text: &str) -> Option<String> {
    let inner = text.trim().strip_prefix("#[")?.strip_suffix(']')?.trim();
    let value = inner.strip_prefix("path")?.trim_start().strip_prefix('=')?;
    let quoted = value.trim().strip_prefix('"')?.strip_suffix('"')?;
    Some(quoted.to_string())
}
