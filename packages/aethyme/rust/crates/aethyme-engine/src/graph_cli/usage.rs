//! Pretty JSON with a stable key order.

use super::*;

pub(super) fn usage_line(subcommand: &str) -> String {
    if TARGET_SUBCOMMANDS.contains(&subcommand) {
        format!("usage: aethyme graph {subcommand} <repo_path> <target> [--json|--json-output]")
    } else {
        format!("usage: aethyme graph {subcommand} <repo_path> [--json|--json-output]")
    }
}

/// Per-subcommand help for `aethyme graph <subcommand> --help`.
pub(super) fn graph_help() -> String {
    let mut out = String::from("aethyme graph — repository graph lifecycle and navigation\n\n");
    for subcommand in NAVIGATION_SUBCOMMANDS {
        out.push_str(&format!("  {}\n", usage_line(subcommand)));
    }
    out.push_str(
        "\nLifecycle subcommands (status, units, materialize, refresh, impact) are \
         documented by `aethyme graph --help`.\n",
    );
    out
}

/// Require the target positional for subcommands that take one.
pub(super) fn require_target<'a>(
    subcommand: &str,
    target: Option<&'a str>,
) -> Result<&'a str, CliError> {
    target.ok_or_else(|| CliError::usage(usage_line(subcommand)))
}
