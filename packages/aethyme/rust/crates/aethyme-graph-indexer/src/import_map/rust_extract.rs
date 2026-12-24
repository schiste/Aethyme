//! References of one Rust file: `mod x;`, `use`, `extern crate`, `include!`,
//! and paths written in code (`crate::a::f()`, `other::T`, macro arguments).
//!
//! `RawRef::names` carries what resolution needs: `in:<name>` for each inline
//! module the item sits in (outermost first), `path:<file>` for a
//! `#[path = "..."]`, `as:<alias>` for a renamed `use` or `extern crate`,
//! `glob` for `use a::*`, and `expr` for a path that is not a `use`. Comments
//! and string literals are not items, so the parser never reports them.
//!
//! The walk keeps its own stack, so a deeply nested file cannot overflow the
//! thread; a node deeper than [`MAX_DEPTH`] is not read and the file is marked
//! incomplete.

use aethyme_graph_storage::main_graph::{EdgeKind, RawRef};
use ra_ap_syntax::ast::{self, HasAttrs, HasName};
use ra_ap_syntax::{AstNode, Edition, SourceFile, SyntaxNode};

use super::rust_items::include_ref;
use super::rust_paths::{extern_crate_ref, path_ref, token_paths};
use super::rust_use::{attr_refs, path_attr, use_refs};
use super::{note_incomplete, push_ref};

pub(super) const INLINE: &str = "in:";
pub(super) const PATH_ATTR: &str = "path:";
pub(super) const ALIAS: &str = "as:";
pub(super) const GLOB: &str = "glob";
pub(super) const EXPR: &str = "expr";
/// Deepest syntax node read.
const MAX_DEPTH: usize = 2048;

pub(super) fn extract_rust(text: &str) -> Vec<RawRef> {
    extract_to_depth(text, MAX_DEPTH)
}

/// [`extract_rust`] reading no node deeper than `max_depth`.
pub(super) fn extract_to_depth(text: &str, max_depth: usize) -> Vec<RawRef> {
    let tree = SourceFile::parse(text, Edition::CURRENT).tree();
    let mut refs = Vec::new();
    // Inline-module contexts, by index; a stack entry names its context.
    let mut contexts: Vec<Vec<String>> = vec![Vec::new()];
    let mut stack: Vec<(SyntaxNode, usize, usize)> = vec![(tree.syntax().clone(), 0, 0)];
    while let Some((node, context, depth)) = stack.pop() {
        if depth > max_depth {
            note_incomplete();
            continue;
        }
        for child in node.children() {
            if let Some(next) = visit(&child, &mut contexts, context, &mut refs) {
                stack.push((child, next, depth + 1));
            }
        }
    }
    refs
}

/// Record what `node` references; the context to read its children in, or
/// `None` to leave them unread.
pub(super) fn visit(
    node: &SyntaxNode,
    contexts: &mut Vec<Vec<String>>,
    context: usize,
    refs: &mut Vec<RawRef>,
) -> Option<usize> {
    let here = contexts[context].clone();
    let inline: Vec<String> = here.iter().map(|name| format!("{INLINE}{name}")).collect();
    if let Some(module) = ast::Module::cast(node.clone()) {
        let name = module.name()?.text().to_string();
        if module.item_list().is_some() {
            let mut inner = here;
            inner.push(name);
            contexts.push(inner);
            return Some(contexts.len() - 1);
        }
        let mut names = inline;
        names.extend(
            module
                .attrs()
                .find_map(|attr| path_attr(&attr.syntax().text().to_string()))
                .map(|value| format!("{PATH_ATTR}{value}")),
        );
        push_ref(refs, EdgeKind::Import, &format!("mod {name}"), names);
        return None;
    }
    if let Some(item) = ast::Use::cast(node.clone()) {
        use_refs(&item, &inline, refs);
        return None;
    }
    if let Some(item) = ast::ExternCrate::cast(node.clone()) {
        extern_crate_ref(&item, refs);
        return None;
    }
    if let Some(call) = ast::MacroCall::cast(node.clone()) {
        include_ref(&call, &inline, refs);
    }
    if let Some(path) = ast::Path::cast(node.clone()) {
        if node
            .parent()
            .is_some_and(|parent| ast::Path::can_cast(parent.kind()))
        {
            return Some(context);
        }
        path_ref(&path, &inline, refs);
    }
    if ast::TokenTree::can_cast(node.kind()) {
        token_paths(node, &inline, refs);
        return None;
    }
    if let Some(attr) = ast::Attr::cast(node.clone()) {
        attr_refs(&attr, &inline, refs);
        return None;
    }
    // Visibilities name scopes, not imports.
    (!ast::Visibility::can_cast(node.kind())).then_some(context)
}
