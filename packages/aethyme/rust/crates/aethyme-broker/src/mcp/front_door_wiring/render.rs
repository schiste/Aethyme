use super::*;

impl FileKind {
    pub(super) fn agent(self) -> &'static str {
        match self {
            FileKind::Codex => "codex",
            FileKind::ClaudeUser | FileKind::ClaudeSettings => "claude",
        }
    }
}

/// The new text of a file and what changed. `Err` names a problem without
/// quoting the file.
pub fn render(
    kind: FileKind,
    text: &str,
    wiring: &Wiring,
) -> Result<(String, Vec<Change>), String> {
    match kind {
        FileKind::Codex => render_codex(text, wiring),
        FileKind::ClaudeUser => render_claude_user(text, wiring),
        FileKind::ClaudeSettings => render_claude_settings(text, wiring),
    }
}

pub(super) fn toml_error(text: &str, error: &toml_edit::TomlError) -> String {
    match error.span() {
        Some(span) => format!(
            "TOML syntax error on line {}",
            text[..span.start.min(text.len())].matches('\n').count() + 1
        ),
        None => "TOML syntax error".to_string(),
    }
}
