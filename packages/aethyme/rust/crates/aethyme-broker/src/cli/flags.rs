//! Per-subcommand flag validation: which flags each subcommand reads.

use super::*;

mod rules;

pub(super) use rules::FLAG_RULES;

/// Flags every subcommand accepts. `-h`/`--help` never reach validation: the
/// parser turns them into help before a subcommand can see them.
pub(super) const GLOBAL_FLAGS: &[&str] = &["--json", "--json-output"];

/// Flags whose parser arms consume the following argv token as their value.
/// `json_requested` uses this when recovering JSON mode from an invalid
/// invocation; keep it aligned with the `iter.next()` arms in `parse`.
pub(super) const VALUE_FLAGS: &[&str] = &[
    "--adapter",
    "--agent",
    "--after-session",
    "--ai-provider",
    "--automation-id",
    "--base",
    "--before",
    "--body-file",
    "--broker-bin",
    "--checks-timeout",
    "--claim",
    "--cleanup-command",
    "--closed-before-ms",
    "--cmd",
    "--commits",
    "--completed-for-commit",
    "--confirm",
    "--cross-session",
    "--days",
    "--deadline-ms",
    "--dispatch-after",
    "--effect",
    "--entry",
    "--error-code",
    "--events",
    "--exclude-authors",
    "--fingerprint",
    "--form",
    "--format",
    "--from",
    "--gates-workflow",
    "--generation",
    "--grant-out",
    "--head",
    "--id",
    "--idle-hours",
    "--keep-days",
    "--key",
    "--kind",
    "--label",
    "--lane",
    "--limit",
    "--main-timeout",
    "--max-minutes",
    "--merge-method",
    "--message",
    "--note",
    "--only",
    "--operation",
    "--outcome",
    "--output",
    "--path",
    "--policy",
    "--poll-seconds",
    "--pr",
    "--provider",
    "--pull-request",
    "--pull-request-limit",
    "--queue-timeout",
    "--reason",
    "--receipt",
    "--repo",
    "--repo-name",
    "--repo-watch",
    "--request-key",
    "--require",
    "--resolution-file",
    "--reviewer-model",
    "--reviewer-provider",
    "--scope",
    "--scorecard",
    "--seconds",
    "--session",
    "--session-limit",
    "--service-directory",
    "--set",
    "--short-name",
    "--since",
    "--since-revision",
    "--source",
    "--stack-on",
    "--state",
    "--status",
    "--tab-name",
    "--tabs-file",
    "--target",
    "--task",
    "--timeout",
    "--title",
    "--to-session",
    "--duplicate-of",
    "--ttl",
    "--type",
    "--units",
    "--upstream",
    "--verdict",
    "--wait",
    "--watch",
    "--window",
    "--worker",
    "--worktree",
    "--write-resolution-template",
];

/// Extra guidance for a refusal whose plausible cause the generic list does not
/// explain, keyed by the one-word subcommand and the flag.
pub(super) const FLAG_REFUSAL_HINTS: &[(&str, &str, &str)] = &[(
    "adopt",
    "--base",
    "--base does not apply to broker adopt: adopting registers an existing worktree, whose branch already has its own \
     history. Use broker start --base <ref> to cut a new branch from a chosen base.",
)];

/// The `FLAG_RULES` entry that governs `subcommand` with these positionals, as
/// its path and flags. `None` for a subcommand the table does not know, which
/// the dispatcher then reports as unknown.
pub(super) fn flag_rule(
    subcommand: &str,
    positional: &[String],
) -> Option<(String, Vec<&'static str>)> {
    let entries: Vec<(Vec<&str>, &'static [&'static str])> = FLAG_RULES
        .iter()
        .filter_map(|(path, flags)| {
            let words: Vec<&str> = path.split(' ').collect();
            (words[0] == subcommand).then_some((words, *flags))
        })
        .collect();
    if entries.is_empty() {
        return None;
    }
    let action_match = entries
        .iter()
        .filter(|(words, _)| {
            words.len() > 1
                && words.len() - 1 <= positional.len()
                && words[1..]
                    .iter()
                    .zip(positional)
                    .all(|(word, given)| word == given)
        })
        .max_by_key(|(words, _)| words.len());
    if let Some((words, flags)) = action_match {
        return Some((words.join(" "), flags.to_vec()));
    }
    let has_actions = entries.iter().any(|(words, _)| words.len() > 1);
    if let Some((_, flags)) = entries.iter().find(|(words, _)| words.len() == 1)
        && (positional.is_empty() || !has_actions)
    {
        return Some((subcommand.to_string(), flags.to_vec()));
    }
    let mut union: Vec<&'static str> = Vec::new();
    for (_, flags) in &entries {
        for flag in *flags {
            if !union.contains(flag) {
                union.push(flag);
            }
        }
    }
    Some((subcommand.to_string(), union))
}

/// The command paths at which `flag` is valid, in table order.
pub(super) fn flag_valid_at(flag: &str) -> Vec<&'static str> {
    FLAG_RULES
        .iter()
        .filter(|(_, flags)| flags.contains(&flag))
        .map(|(path, _)| *path)
        .collect()
}

/// Why `flags` cannot be given to `subcommand` with these positionals, or
/// `None` when every flag is one it reads.
pub(super) fn flag_refusal(
    subcommand: &str,
    positional: &[String],
    flags: &[String],
) -> Option<String> {
    let (path, allowed) = flag_rule(subcommand, positional)?;
    let flag = flags
        .iter()
        .find(|flag| !GLOBAL_FLAGS.contains(&flag.as_str()) && !allowed.contains(&flag.as_str()))?;
    let flag_label = if flag == "--" {
        "`--` (the command separator)".to_string()
    } else {
        format!("`{flag}`")
    };
    let valid_at = flag_valid_at(flag);
    let mut message = if valid_at.is_empty() {
        format!("{flag_label} is not valid for `broker {path}`")
    } else {
        format!(
            "{flag_label} is not valid for `broker {path}`; it applies to: {}",
            valid_at.join(", ")
        )
    };
    if let Some((_, _, hint)) = FLAG_REFUSAL_HINTS
        .iter()
        .find(|(command, hinted, _)| *command == subcommand && hinted == flag)
    {
        message.push_str(". ");
        message.push_str(hint);
    }
    Some(message)
}

/// Refuse any flag the subcommand does not read, as a usage error.
pub(super) fn validate_flags(subcommand: &str, parsed: &Parsed) -> Result<(), UsageError> {
    match flag_refusal(subcommand, &parsed.positional, &parsed.given_flags) {
        Some(message) => Err(UsageError::Exit {
            message,
            code: crate::exit_status::USAGE,
        }),
        None => Ok(()),
    }
}
