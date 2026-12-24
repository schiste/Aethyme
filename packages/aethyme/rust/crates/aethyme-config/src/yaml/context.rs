//! Located errors and the position of nodes in the document.

use super::*;

impl Context<'_> {
    pub(super) fn error(
        &self,
        location: Option<Location>,
        key_path: &str,
        code: &'static str,
        message: impl Into<String>,
    ) -> ConfigSourceError {
        ConfigSourceError::Invalid {
            path: self.path.to_path_buf(),
            location,
            key_path: (!key_path.is_empty()).then(|| key_path.to_string()),
            code,
            message: message.into(),
        }
    }

    /// Location of the node at `query`: its key when it is a mapping entry,
    /// otherwise its value.
    pub(super) fn locate(&self, query: &str) -> Option<Location> {
        self.document
            .key_span(query)
            .or_else(|| self.document.span_at(query))
            .map(|(start, _)| self.index.locate(start))
    }
}

pub(super) fn root_value_location(context: &Context<'_>) -> Option<Location> {
    let mut offset = 0;
    for child in context.document.syntax().children() {
        let kind = match child {
            GreenChild::Token { kind, .. } => *kind,
            GreenChild::Node(node) => node.kind(),
        };
        if !is_trivia(kind)
            && !matches!(
                kind,
                SyntaxKind::Directive | SyntaxKind::DocStart | SyntaxKind::DocEnd
            )
        {
            return Some(context.index.locate(offset));
        }
        offset += child.text_len();
    }
    None
}

pub(super) fn is_trivia(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::Whitespace | SyntaxKind::Newline | SyntaxKind::Comment | SyntaxKind::Bom
    )
}
