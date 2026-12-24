//! Recognising agent and MCP server processes from their command lines.

use super::*;

fn argv0_basename(command: &str) -> &str {
    // The executable path may contain spaces ("Application Support"), so cut
    // at the first token that is not part of an absolute path only when the
    // path has no further `/`; the basename of the first token is enough to
    // recognise every launcher this module cares about.
    let first = command.split_whitespace().next().unwrap_or_default();
    first.rsplit('/').next().unwrap_or(first)
}

/// `codex` or `claude` when the process is an agent session.
pub(crate) fn agent_kind(command: &str) -> Option<&'static str> {
    let exe = argv0_basename(command);
    let mut args = command.split_whitespace().skip(1);
    match exe {
        "codex" => Some("codex"),
        // `claude --chrome-native-host` is Chrome's helper, not a session.
        "claude" if !command.contains("--chrome-native-host") => Some("claude"),
        "node" | "nodejs" | "bun" => {
            let script = args.find(|arg| !arg.starts_with('-'))?;
            if script.contains("@openai/codex") {
                Some("codex")
            } else if script.contains("@anthropic-ai/claude-code") {
                Some("claude")
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Tools that mention an MCP server's name without being one.
const NOT_A_SERVER: &[&str] = &[
    "rg", "grep", "egrep", "fgrep", "ag", "git", "cat", "tail", "head", "less", "more", "vim",
    "vi", "nano", "ps", "pgrep", "pkill", "kill", "sed", "awk", "find", "ls", "cargo", "rustc",
    "make", "sleep", "tee", "sh", "bash", "zsh", "dash", "fish", "lockf", "xargs", "env",
];

fn has_segment(command: &str, wanted: &str) -> bool {
    command
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|segment| segment.eq_ignore_ascii_case(wanted))
}

/// The server kind of a process, by command line. Agents, shells and
/// inspection tools are never servers.
pub(crate) fn classify_server(command: &str) -> Option<ServerKind> {
    if agent_kind(command).is_some() || NOT_A_SERVER.contains(&argv0_basename(command)) {
        return None;
    }
    let lower = command.to_ascii_lowercase();
    if !has_segment(&lower, "mcp") {
        return None;
    }
    Some(if lower.contains("mcp-mordor") {
        ServerKind::MordorMcp
    } else if lower.contains("google-mcp-server") {
        ServerKind::GoogleMcpServer
    } else if lower.contains("@playwright/mcp") || lower.contains("playwright-mcp") {
        ServerKind::PlaywrightMcp
    } else if lower.contains("chrome-devtools-mcp") {
        ServerKind::ChromeDevtoolsMcp
    } else if lower.contains("chau7") {
        ServerKind::Chau7
    } else {
        ServerKind::OtherMcp
    })
}
