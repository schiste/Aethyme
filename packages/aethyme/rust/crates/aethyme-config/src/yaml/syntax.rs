//! The lossless tree pass: tags, merge keys and non-string keys.

use super::*;

/// Walk the lossless tree for what the typed value cannot show: tags and
/// non-string mapping keys.
pub(super) fn check_syntax(
    context: &Context<'_>,
    node: &GreenNode,
    offset: usize,
) -> Result<(), ConfigSourceError> {
    let mut position = offset;
    let mut expect_flow_key = false;
    let mut key_done = false;
    let is_entry = node.kind() == SyntaxKind::MappingEntry;
    let is_flow_mapping = node.kind() == SyntaxKind::FlowMapping;
    for child in node.children() {
        let start = position;
        position += child.text_len();
        let kind = match child {
            GreenChild::Token { kind, .. } => *kind,
            GreenChild::Node(inner) => inner.kind(),
        };
        if is_trivia(kind) {
            continue;
        }
        if kind == SyntaxKind::TagMark {
            let tag = child.token_text(context.text, start).unwrap_or("!");
            return Err(context.error(
                Some(context.index.locate(start)),
                "",
                "yaml_tag",
                format!("YAML tags are not accepted (found `{tag}`)"),
            ));
        }
        if is_flow_mapping {
            match kind {
                SyntaxKind::OpenBrace | SyntaxKind::Comma => {
                    expect_flow_key = true;
                    if let GreenChild::Node(inner) = child {
                        check_syntax(context, inner, start)?;
                    }
                    continue;
                }
                SyntaxKind::ColonIndicator | SyntaxKind::CloseBrace => {
                    expect_flow_key = false;
                    continue;
                }
                SyntaxKind::AnchorMark => continue,
                _ if expect_flow_key => {
                    expect_flow_key = false;
                    check_key(context, child, kind, start)?;
                }
                _ => {}
            }
        } else if is_entry && !key_done {
            match kind {
                SyntaxKind::ColonIndicator => {
                    key_done = true;
                    continue;
                }
                SyntaxKind::AnchorMark => continue,
                _ => {
                    key_done = true;
                    check_key(context, child, kind, start)?;
                }
            }
        }
        if let GreenChild::Node(inner) = child {
            check_syntax(context, inner, start)?;
        }
    }
    Ok(())
}

fn check_key(
    context: &Context<'_>,
    child: &GreenChild,
    kind: SyntaxKind,
    start: usize,
) -> Result<(), ConfigSourceError> {
    let refuse = |what: String| {
        Err(context.error(
            Some(context.index.locate(start)),
            "",
            "yaml_non_string_key",
            format!(
                "mapping keys must be strings; this key is {what}. Quote it to use it as a string"
            ),
        ))
    };
    match kind {
        SyntaxKind::PlainScalar => {
            let text = child.token_text(context.text, start).unwrap_or("").trim();
            if text == "<<" {
                return Err(context.error(
                    Some(context.index.locate(start)),
                    "",
                    "yaml_merge_key",
                    MERGE_KEY_MESSAGE,
                ));
            }
            match plain_scalar_type(text) {
                Some(kind) => refuse(format!("a YAML {kind} (`{text}`)")),
                None => Ok(()),
            }
        }
        SyntaxKind::SingleQuotedScalar
        | SyntaxKind::DoubleQuotedScalar
        | SyntaxKind::LiteralScalar
        | SyntaxKind::FoldedScalar => Ok(()),
        SyntaxKind::QuestionIndicator => refuse("an explicit complex key (`?`)".to_string()),
        SyntaxKind::AliasMark => refuse("an alias".to_string()),
        SyntaxKind::FlowMapping | SyntaxKind::FlowSequence => refuse("a collection".to_string()),
        _ => Ok(()),
    }
}
