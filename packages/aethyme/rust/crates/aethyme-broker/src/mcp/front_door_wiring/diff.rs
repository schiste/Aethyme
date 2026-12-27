use super::*;

/// The text with credentials masked, formatting kept as far as the parser
/// allows; text that does not parse is replaced by a note.
pub(super) fn masked(kind: FileKind, text: &str) -> String {
    match kind {
        FileKind::Codex => match text.parse::<toml_edit::DocumentMut>() {
            Ok(mut document) => {
                mask_toml(document.as_item_mut(), "");
                document.to_string()
            }
            Err(_) => "(unparsable)\n".into(),
        },
        FileKind::ClaudeUser | FileKind::ClaudeSettings => {
            match serde_json::from_str::<Value>(text) {
                Ok(mut value) => {
                    mask_json_value("", &mut value);
                    serde_json::to_string_pretty(&value).unwrap_or_default() + "\n"
                }
                Err(_) => "(unparsable)\n".into(),
            }
        }
    }
}

/// A unified diff of the two texts with credentials masked. JSON files are
/// compared in a normalised rendering, so the diff shows content, not the
/// file's own spacing.
pub fn masked_diff(kind: FileKind, before: &str, after: &str, label: &str) -> String {
    let (old, new) = (masked(kind, before), masked(kind, after));
    if old == new {
        return String::new();
    }
    TextDiff::from_lines(&old, &new)
        .unified_diff()
        .context_radius(2)
        .header(&format!("{label} (before)"), &format!("{label} (after)"))
        .to_string()
}

pub(super) fn targets(files: &Files, agent: Option<&str>) -> Vec<(FileKind, Target)> {
    let wants = |name: &str| agent.is_none_or(|agent| agent == name);
    let mut out = Vec::new();
    let target = |kind: TargetKind, path: &PathBuf| Target {
        kind,
        path: path.clone(),
        writable: true,
        not_writable_reason: None,
    };
    if wants("codex")
        && let Some(path) = &files.locations.codex
    {
        out.push((FileKind::Codex, target(TargetKind::CodexToml, path)));
    }
    if wants("claude") {
        if let Some(path) = &files.locations.claude {
            out.push((FileKind::ClaudeUser, target(TargetKind::ClaudeUser, path)));
        }
        if let Some(path) = &files.claude_settings {
            out.push((
                FileKind::ClaudeSettings,
                target(TargetKind::ClaudeUser, path),
            ));
        }
    }
    out
}
