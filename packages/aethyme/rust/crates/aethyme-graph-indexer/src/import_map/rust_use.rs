//! `use` declarations and `#[path]` attributes of a Rust file.

use aethyme_graph_storage::main_graph::{EdgeKind, RawRef};
use ra_ap_syntax::AstNode;
use ra_ap_syntax::ast::{self, HasName, HasVisibility};

use super::push_ref;
use super::rust_extract::{ALIAS, GLOB};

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
