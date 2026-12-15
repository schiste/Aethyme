//! References of one Rust file: `mod x;` declarations and `use` paths.
//!
//! A `mod x;` becomes the reference `mod x`; a `use a::{b, c::d}` becomes one
//! reference per leaf (`a::b`, `a::c::d`), `pub use` being a re-export.
//! `RawRef::names` carries the context resolution needs: `in:<name>` for each
//! inline module the item sits in, outermost first, and `path:<file>` for a
//! `#[path = "..."]` attribute. Comments and string literals are not items, so
//! the parser never reports them.

use aethyme_graph_storage::main_graph::{EdgeKind, RawRef};
use ra_ap_syntax::ast::{HasAttrs, HasName, HasVisibility};
use ra_ap_syntax::{AstNode, Edition, SourceFile, SyntaxNode, ast};

use super::push_ref;

pub(super) const INLINE: &str = "in:";
pub(super) const PATH_ATTR: &str = "path:";

pub(super) fn extract_rust(text: &str) -> Vec<RawRef> {
    let tree = SourceFile::parse(text, Edition::CURRENT).tree();
    let mut refs = Vec::new();
    walk(tree.syntax(), &mut Vec::new(), &mut refs);
    refs
}

fn walk(node: &SyntaxNode, inline: &mut Vec<String>, refs: &mut Vec<RawRef>) {
    let context = |inline: &[String]| -> Vec<String> {
        inline
            .iter()
            .map(|name| format!("{INLINE}{name}"))
            .collect()
    };
    for child in node.children() {
        if let Some(module) = ast::Module::cast(child.clone()) {
            let Some(name) = module.name().map(|name| name.text().to_string()) else {
                continue;
            };
            if let Some(items) = module.item_list() {
                inline.push(name);
                walk(items.syntax(), inline, refs);
                inline.pop();
            } else {
                let mut names = context(inline);
                names.extend(
                    module
                        .attrs()
                        .find_map(|attr| path_attr(&attr.syntax().text().to_string()))
                        .map(|value| format!("{PATH_ATTR}{value}")),
                );
                push_ref(refs, EdgeKind::Import, &format!("mod {name}"), names);
            }
        } else if let Some(item) = ast::Use::cast(child.clone()) {
            let kind = if item.visibility().is_some() {
                EdgeKind::Reexport
            } else {
                EdgeKind::Import
            };
            if let Some(tree) = item.use_tree() {
                let mut paths = Vec::new();
                leaves(&tree, "", &mut paths);
                for path in paths {
                    push_ref(refs, kind, &path, context(inline));
                }
            }
        } else {
            walk(&child, inline, refs);
        }
    }
}

/// Every leaf path of a use tree, with `{self}` folded into its prefix.
fn leaves(tree: &ast::UseTree, prefix: &str, out: &mut Vec<String>) {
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
            leaves(&child, &joined, out);
        }
        return;
    }
    let leaf = joined.strip_suffix("::self").unwrap_or(&joined);
    if !leaf.is_empty() {
        out.push(leaf.to_string());
    }
}

/// The value of a `#[path = "..."]` attribute, from its source text.
fn path_attr(text: &str) -> Option<String> {
    let inner = text.trim().strip_prefix("#[")?.strip_suffix(']')?.trim();
    let value = inner.strip_prefix("path")?.trim_start().strip_prefix('=')?;
    let value = value.trim();
    let quoted = value.strip_prefix('"')?.strip_suffix('"')?;
    Some(quoted.to_string())
}
