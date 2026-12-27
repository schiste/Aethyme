use super::*;

pub(super) fn program_basename(argv: &[String]) -> String {
    argv.first()
        .map(|program| program.rsplit('/').next().unwrap_or(program).to_string())
        .unwrap_or_default()
}

pub(super) fn is_connect(argv: &[String]) -> bool {
    program_basename(argv) == "aethyme"
        && argv.get(1).map(String::as_str) == Some("mcp")
        && argv.get(2).map(String::as_str) == Some("connect")
}

/// The rewritten text: each change's `command` becomes `aethyme` and its
/// `args` the change's arguments; nothing else is touched.
pub(super) fn rewrite(
    kind: TargetKind,
    text: &str,
    changes: &[Location],
    aethyme: &str,
) -> Result<String, String> {
    match kind {
        TargetKind::CodexToml => rewrite_toml(text, changes, aethyme),
        TargetKind::ClaudeUser | TargetKind::ProjectJson => rewrite_json(text, changes, aethyme),
    }
}
