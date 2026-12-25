//! Assessing one `gh` command.

use super::*;

/// Assess `gh <args>` run against `repository` (`owner/name`, the exact
/// `--repo` the broker hands gh).
pub(crate) fn assess(args: &[String], repository: &str) -> Verdict {
    let tokens: Vec<&str> = args.iter().map(String::as_str).collect();
    let Some((&command, rest)) = tokens.split_first() else {
        return unverifiable("no gh command");
    };
    let action = rest.first().copied().unwrap_or("");
    if command == "api" {
        return assess_api(rest, repository);
    }
    // `--web` runs the configured browser, which is a command.
    if rest.iter().any(|token| *token == "--web" || *token == "-w") {
        return unverifiable("`--web` / `-w` opens a browser, which runs a configurable command");
    }
    // A download writes files. Only the exact forms that write into the
    // working directory are accepted; any destination is unverifiable.
    if matches!(command, "run" | "release") && action == "download" {
        return assess_download(command, &rest[1..]);
    }
    if command == "pr" && action == "merge" {
        return assess_pr_merge(&rest[1..]);
    }
    if command == "pr" && matches!(action, "close" | "reopen") && is_close_or_reopen(&rest[1..]) {
        return Verdict::NoRefWrite;
    }
    if let ["pr", "update-branch", number] = tokens.as_slice()
        && is_number(number)
    {
        return Verdict::PrUpdateBranch((*number).to_string());
    }
    if command == "pr" && action == "create" {
        // Without an explicit head, gh pushes the current branch with git,
        // which runs the repository's configuration.
        if let Err(why) = require_explicit_head(&rest[1..]) {
            return unverifiable(why);
        }
        return assess_pr_base(&rest[1..]);
    }
    if command == "pr" && action == "edit" {
        return assess_pr_base(&rest[1..]);
    }
    if NO_REF_WRITE.iter().any(|(known, known_action)| {
        *known == command && (*known_action == "*" || *known_action == action)
    }) {
        return Verdict::NoRefWrite;
    }
    unverifiable(format!(
        "`gh {command} {action}` is not on the broker's list of gh commands that cannot write \
         a branch ref (an alias, an extension, or a command that can delete or rewrite one)"
    ))
}
