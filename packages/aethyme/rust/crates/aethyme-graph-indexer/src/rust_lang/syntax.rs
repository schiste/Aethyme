//! Signatures, ranges and visibility.

use super::*;

pub(in crate::rust_lang) fn synthesize_function_signature(
    name: &str,
    parameters: &[ParameterSignature],
    is_async: bool,
) -> String {
    let prefix = if is_async { "async fn" } else { "fn" };
    let params_str = parameters
        .iter()
        .map(|p| {
            if let Some(ty) = &p.type_str {
                format!("{}: {ty}", p.name)
            } else {
                p.name.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!("{prefix} {name}({params_str})")
}

pub(in crate::rust_lang) fn node_range(
    node: &SyntaxNode,
    line_index: &LineIndex,
) -> Result<SourceRange, LanguageIndexError> {
    let range = node.text_range();
    let start = line_index.line_at(u32::from(range.start()) as usize);
    let end = line_index.line_at(u32::from(range.end()) as usize);
    SourceRange::new(start, end).map_err(|e| LanguageIndexError::NodeConstruction {
        message: format!("source range: {e}"),
    })
}

pub(in crate::rust_lang) fn visibility_from_rust(vis: Option<ast::Visibility>) -> Visibility {
    // Rust's `pub` keyword presence → Public; otherwise the item is
    // module-private. Granular variants (`pub(crate)`, `pub(super)`,
    // `pub(in path)`) all collapse to Module in our schema's
    // 4-variant taxonomy.
    //
    // Heuristic: ast::Visibility's source text gives us the easiest
    // way to discriminate "bare pub" from "pub(crate)" etc. across
    // ra_ap_syntax versions where the typed API has churned.
    match vis {
        Some(v) => {
            let text = v.syntax().text().to_string();
            let trimmed = text.trim();
            if trimmed == "pub" {
                Visibility::Public
            } else {
                Visibility::Module
            }
        }
        None => Visibility::Module,
    }
}
