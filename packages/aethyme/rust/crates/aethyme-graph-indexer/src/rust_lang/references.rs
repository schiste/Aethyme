//! Call placeholders and flattened `use` trees.

use super::*;

// ─── Calls ───────────────────────────────────────────────────────────
//
// Each callable body contributes one `UnresolvedSymbol` placeholder plus
// a `Calls` edge per syntactic callee. The linker rewrites a placeholder
// to a concrete node when the repository disambiguates it; otherwise
// the placeholder persists as an `UnresolvedSymbol` node. See
// `rust_calls` for the extraction rules and the deliberate omissions
// (method calls and macro invocations).

pub(in crate::rust_lang) fn emit_calls_for_fn(
    f: &ast::Fn,
    repo: &str,
    source_path: &str,
    caller_id: &NodeId,
    line_index: &LineIndex,
    nodes: &mut Vec<Node>,
    edges: &mut Vec<Edge>,
) -> Result<(), LanguageIndexError> {
    let Some(body) = f.body() else {
        return Ok(());
    };
    let calls = rust_calls::collect_calls(&body, |offset| line_index.line_at(offset));
    rust_calls::emit_call_placeholders(repo, source_path, caller_id, calls, nodes, edges)
}

// ─── Imports (Phase 4.6 stage 1) ─────────────────────────────────────
//
// Rust's `use` tree can be deeply nested. The walker emits one
// `UnresolvedSymbol` placeholder per leaf binding + one `Imports`
// edge per placeholder. The recursion's `prefix` accumulates the
// path segments above the current node so each leaf produces a
// fully-qualified import_path.
//
//   `use a::b::c;`            → leaf c, prefix "a::b", path "a::b::c",
//                                binding "c", is_named=true
//   `use a::b::c as d;`       → leaf c, binding "d", path "a::b::c",
//                                is_named=true
//   `use a::*;`               → star leaf, binding "*", path "a::*",
//                                is_namespace=true
//   `use a::{b, c::d as e};`  → two leaves:
//                                (b, path "a::b") + (e, path "a::c::d")
//   `use crate::foo::bar;`    → binding "bar", path "crate::foo::bar"
//
// `extern crate foo;` is ignored in v1 — it's a 2015-edition
// construct that's near-extinct in modern Rust.

#[allow(clippy::too_many_arguments)]
pub(in crate::rust_lang) fn flatten_use_tree(
    tree: &ast::UseTree,
    prefix: &str,
    repo: &str,
    source_path: &str,
    file_id: &NodeId,
    nodes: &mut Vec<Node>,
    edges: &mut Vec<Edge>,
) -> Result<(), LanguageIndexError> {
    let path_text = tree
        .path()
        .map(|p| p.syntax().text().to_string())
        .unwrap_or_default();

    let combined = if prefix.is_empty() {
        path_text
    } else if path_text.is_empty() {
        prefix.to_string()
    } else {
        format!("{prefix}::{path_text}")
    };

    // Group form: `use a::{b, c}` — recurse on each child using
    // `combined` as the new prefix.
    if let Some(list) = tree.use_tree_list() {
        for child in list.use_trees() {
            flatten_use_tree(&child, &combined, repo, source_path, file_id, nodes, edges)?;
        }
        return Ok(());
    }

    let is_star = tree.star_token().is_some();
    let (binding, import_path) = if is_star {
        ("*".to_string(), format!("{combined}::*"))
    } else if let Some(rename) = tree.rename() {
        // `use a::b as c;` — the binding is `c`. The rename's
        // .name() returns the alias identifier.
        let alias = rename
            .name()
            .map(|n| n.text().to_string())
            .unwrap_or_default();
        if alias.is_empty() {
            return Ok(());
        }
        (alias, combined.clone())
    } else {
        // No alias, no star, no group — plain leaf. Binding is
        // the last `::`-separated segment of `combined`.
        let last = combined
            .rsplit("::")
            .next()
            .unwrap_or(&combined)
            .trim()
            .to_string();
        if last.is_empty() || combined.is_empty() {
            return Ok(());
        }
        (last, combined.clone())
    };

    let placeholder = UnresolvedSymbol::new(
        repo,
        source_path,
        &binding,
        // Star imports bring in everything as a namespace; plain
        // leaves are usually types / functions / consts — we
        // don't know without resolution.
        if is_star {
            Some(NodeKind::Module)
        } else {
            None
        },
        file_id.clone(),
    )
    .map_err(node_construction_err)?;
    let id = placeholder.id().clone();
    nodes.push(Node::UnresolvedSymbol(placeholder));
    edges.push(Edge::new(
        file_id.clone(),
        id,
        EdgeAttributes::Imports {
            import_path: import_path.into(),
            is_namespace: is_star,
            is_default: false,
            is_named: !is_star,
        },
        Source::Structure,
        Confidence::FULL,
    ));
    Ok(())
}
