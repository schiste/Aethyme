//! Telling an agent process and its session from its command line.

use super::*;

fn basename(word: &str) -> &str {
    word.rsplit('/').next().unwrap_or(word)
}

/// Whether a command line runs Claude Code: its executable is `claude`, or a
/// JavaScript runtime runs `claude` or the `claude-code` package.
pub(crate) fn is_claude(args: &str) -> bool {
    let mut words = args.split_whitespace();
    let Some(first) = words.next() else {
        return false;
    };
    if basename(first) == "claude" {
        return true;
    }
    let runtime = matches!(basename(first), "node" | "bun" | "deno");
    runtime
        && words
            .next()
            .is_some_and(|script| basename(script) == "claude" || script.contains("claude-code"))
}

/// Whether a command line runs Codex: its executable is `codex` (or Codex's
/// native `codex-*` binary), or a JavaScript runtime runs one of them.
pub(crate) fn is_codex(args: &str) -> bool {
    let is_codex_name = |word: &str| {
        let name = basename(word);
        name == "codex" || name.starts_with("codex-")
    };
    let mut words = args.split_whitespace();
    let Some(first) = words.next() else {
        return false;
    };
    if is_codex_name(first) {
        return true;
    }
    matches!(basename(first), "node" | "bun" | "deno") && words.next().is_some_and(is_codex_name)
}

/// Whether any of `command_lines` names `session_id`.
pub(crate) fn names_session(command_lines: &[String], session_id: &str) -> bool {
    command_lines.iter().any(|line| {
        providers::uuids_in(line)
            .iter()
            .any(|found| found == session_id)
    })
}
