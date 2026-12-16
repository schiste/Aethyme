//! Paths written in code rather than in a `use`: `crate::a::f()`,
//! `other_crate::T`, `super::x::Y`, paths in macro arguments, `extern crate`
//! and `include!`.

use aethyme_graph_storage::main_graph::{EdgeKind, RawRef};
use ra_ap_syntax::ast::{self, HasName};
use ra_ap_syntax::{AstNode, NodeOrToken, SyntaxKind, SyntaxNode};

use super::push_ref;
use super::rust_extract::{ALIAS, EXPR};

const PRIMITIVES: [&str; 17] = [
    "i8", "i16", "i32", "i64", "i128", "isize", "u8", "u16", "u32", "u64", "u128", "usize", "f32",
    "f64", "bool", "char", "str",
];

/// Whether a path whose first segment is `first` may name a module or crate:
/// a keyword root, or a lowercase identifier that is not a primitive type.
pub(super) fn may_be_module(first: &str) -> bool {
    matches!(first, "crate" | "self" | "super")
        || (first.starts_with(|c: char| c.is_ascii_lowercase() || c == '_')
            && !PRIMITIVES.contains(&first))
}

/// A path expression or type path of two or more segments.
pub(super) fn path_ref(path: &ast::Path, context: &[String], refs: &mut Vec<RawRef>) {
    let mut segments = Vec::new();
    let mut absolute = false;
    for segment in path.segments() {
        // A leading `::` is a token of the first segment: keep it as a prefix.
        absolute |= segments.is_empty() && segment.coloncolon_token().is_some();
        let Some(token) = segment
            .name_ref()
            .and_then(|name| name.syntax().first_token())
        else {
            return;
        };
        segments.push(token.text().to_string());
    }
    if segments.len() < 2 || !may_be_module(&segments[0]) {
        return;
    }
    let mut names = context.to_vec();
    names.push(EXPR.to_string());
    let prefix = if absolute { "::" } else { "" };
    push_ref(
        refs,
        EdgeKind::Import,
        &format!("{prefix}{}", segments.join("::")),
        names,
    );
}

/// `ident :: ident ...` runs of a macro's token tree, which the parser does
/// not read as paths.
pub(super) fn token_paths(tree: &SyntaxNode, context: &[String], refs: &mut Vec<RawRef>) {
    let mut run: Vec<String> = Vec::new();
    let mut absolute = false;
    let flush = |run: &mut Vec<String>, refs: &mut Vec<RawRef>, absolute: &mut bool| {
        if run.len() >= 2 && may_be_module(&run[0]) {
            let mut names = context.to_vec();
            names.push(EXPR.to_string());
            let prefix = if *absolute { "::" } else { "" };
            push_ref(
                refs,
                EdgeKind::Import,
                &format!("{prefix}{}", run.join("::")),
                names,
            );
        }
        *absolute = false;
        run.clear();
    };
    let mut after_separator = false;
    // Inside a token tree the parser keeps `::` as two `:` tokens.
    let mut one_colon = false;
    for element in tree.descendants_with_tokens() {
        let NodeOrToken::Token(token) = element else {
            continue;
        };
        match token.kind() {
            SyntaxKind::WHITESPACE | SyntaxKind::COMMENT => {}
            SyntaxKind::IDENT
            | SyntaxKind::CRATE_KW
            | SyntaxKind::SELF_KW
            | SyntaxKind::SUPER_KW => {
                if after_separator || run.is_empty() {
                    run.push(token.text().to_string());
                } else {
                    flush(&mut run, refs, &mut absolute);
                    run.push(token.text().to_string());
                }
                after_separator = false;
                one_colon = false;
            }
            SyntaxKind::COLON2 => {
                absolute |= run.is_empty();
                after_separator = !run.is_empty();
            }
            SyntaxKind::COLON if one_colon => {
                absolute |= run.is_empty();
                after_separator = !run.is_empty();
                one_colon = false;
                continue;
            }
            SyntaxKind::COLON => {
                one_colon = true;
                continue;
            }
            _ => {
                flush(&mut run, refs, &mut absolute);
                after_separator = false;
            }
        }
    }
    flush(&mut run, refs, &mut absolute);
}

/// `extern crate x [as y];`
pub(super) fn extern_crate_ref(item: &ast::ExternCrate, refs: &mut Vec<RawRef>) {
    let Some(name) = item.name_ref().map(|name| name.text().to_string()) else {
        return;
    };
    let alias = item
        .rename()
        .and_then(|rename| rename.name())
        .map(|name| format!("{ALIAS}{}", name.text()));
    push_ref(
        refs,
        EdgeKind::Import,
        &format!("extern crate {name}"),
        alias.into_iter().collect(),
    );
}
