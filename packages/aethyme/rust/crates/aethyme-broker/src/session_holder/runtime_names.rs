//! Which command lines are agent runtimes.

use super::*;

/// Whether a command line is an agent runtime: its executable is `claude` or
/// `codex` (including Codex's native `codex-*` binary), or it is `node`
/// running one of them.
/// A shared app-server transports many independent tasks. Its process lifetime
/// cannot establish that any one broker session is still being worked on.
pub(crate) fn is_shared_agent_service(args: &str) -> bool {
    let mut words = args.split_whitespace();
    let Some(first) = words.next() else {
        return false;
    };
    let name = |word: &str| word.rsplit('/').next().unwrap_or(word).to_owned();
    let executable = if name(first) == "node" {
        words.next().unwrap_or("")
    } else {
        first
    };
    let executable = name(executable);
    (executable == "codex" || executable.starts_with("codex-"))
        && words.next() == Some("app-server")
}

pub(super) fn is_agent_runtime(args: &str) -> bool {
    if is_shared_agent_service(args) {
        return false;
    }
    let mut words = args.split_whitespace();
    let Some(first) = words.next() else {
        return false;
    };
    let is_agent = |word: &str| {
        let name = word.rsplit('/').next().unwrap_or(word);
        name == "claude" || name == "codex" || name.starts_with("codex-")
    };
    if is_agent(first) {
        return true;
    }
    let first_name = first.rsplit('/').next().unwrap_or(first);
    first_name == "node" && words.next().is_some_and(is_agent)
}
