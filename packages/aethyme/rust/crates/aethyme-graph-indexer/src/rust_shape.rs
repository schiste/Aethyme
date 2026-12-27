//! Syntax-level shape. Never expand untrusted macros or execute build scripts.
use ra_ap_syntax::{AstNode, Edition, SourceFile, SyntaxNode, ast};

pub mod boundary;
#[cfg(test)]
mod tests;

#[derive(Debug, Default)]
pub struct Shape {
    pub functions: u64,
    pub source_lines: u64,
    pub partial: bool,
    pub crate_imports: std::collections::BTreeSet<String>,
}

fn test_item(node: &SyntaxNode) -> bool {
    node.children().filter_map(ast::Attr::cast).any(|attr| {
        let text = attr.syntax().text().to_string();
        let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
        // `test` as a direct member of `all(...)`: the item cannot exist
        // outside a test build. `any(...)` and `not(test)` can, and count.
        let all_requires_test = compact.strip_prefix("#[cfg(all(").is_some_and(|rest| {
            rest.starts_with("test,")
                || rest.strip_suffix("))]").is_some_and(|flat| {
                    !flat.contains('(') && flat.split(',').any(|part| part == "test")
                })
        });
        matches!(
            compact.as_str(),
            "#[test]" | "#[cfg(test)]" | "#[tokio::test]"
        ) || compact.starts_with("#[tokio::test(")
            || all_requires_test
    })
}

/// Measure concrete free functions and methods with bodies, including those
/// in inline modules. Ignore nested helpers, closures and unexpanded macros.
pub fn measure(source: &str) -> Shape {
    let parse = SourceFile::parse(source, Edition::CURRENT);
    let mut shape = Shape {
        partial: !parse.errors().is_empty(),
        ..Shape::default()
    };
    let tree = parse.tree();
    let mut line = 0usize;
    let mut occupied = std::collections::BTreeSet::new();
    let mut hidden_end = 0;
    for element in tree.syntax().descendants_with_tokens() {
        if let Some(node) = element.as_node() {
            if u32::from(node.text_range().start()) < hidden_end {
                continue;
            }
            if test_item(node) {
                hidden_end = u32::from(node.text_range().end());
                continue;
            }
            if let Some(f) = ast::Fn::cast(node.clone())
                && f.body().is_some()
                && !node
                    .ancestors()
                    .skip(1)
                    .any(|p| ast::Fn::can_cast(p.kind()))
            {
                shape.functions += 1;
            }
            if let Some(item) = ast::Use::cast(node.clone())
                && let Some(path) = item.use_tree().and_then(|t| t.path())
            {
                let value = path.syntax().text().to_string();
                if let Some(tail) = value.strip_prefix("crate::") {
                    shape.crate_imports.insert(tail.into());
                }
            }
        } else if let Some(token) = element.as_token() {
            let code =
                !token.kind().is_trivia() && u32::from(token.text_range().start()) >= hidden_end;
            for (index, segment) in token.text().split('\n').enumerate() {
                if index > 0 {
                    line += 1;
                }
                if code && !segment.trim().is_empty() {
                    occupied.insert(line);
                }
            }
        }
    }
    shape.source_lines = occupied.len() as u64;
    shape
}
