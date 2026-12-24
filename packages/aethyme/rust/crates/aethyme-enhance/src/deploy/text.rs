//! Reading, writing and rendering target text.

use super::*;

pub(in crate::deploy) fn render_target(
    repo: &Path,
    relative_path: &str,
    template: &str,
) -> Result<String, String> {
    match relative_path {
        "CLAUDE.md" => render_agents_document(Some(repo)),
        ".claude/skills/aethyme/references/broker.md"
        | ".codex/skills/aethyme/references/broker.md" => Ok(render_broker_reference()),
        _ => Ok(template.to_string()),
    }
}

pub(in crate::deploy) fn read_text(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}

pub(in crate::deploy) fn write_text(repo: &Path, path: &Path, content: &str) -> Result<(), String> {
    ensure_no_symlink_in_path(repo, path)?;
    std::fs::write(path, content).map_err(|e| format!("{}: {e}", path.display()))
}
