//! Per-subcommand flag validation: which flags each subcommand reads.

use super::*;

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
    "--upstream",
    "--verdict",
    "--wait",
    "--watch",
    "--window",
    "--worker",
    "--worktree",
    "--write-resolution-template",
];

/// Which flags each subcommand reads, keyed by its command path.
///
/// The parser fills one shared `Parsed` for every subcommand, so a flag that is
/// valid somewhere parses everywhere. Without this table a flag given to a
/// subcommand that never reads it was silently dropped -- `adopt --claim` in
/// #285 -- which reports a choice the broker never made. Each entry lists the
/// flags its handler actually reads (including flags it reads only to refuse
/// with a sharper message), so nothing that works is refused.
///
/// A path of more than one word is an action (`gates scope`, `watch pr start`)
/// and applies when the positional arguments begin with those words. A
/// one-word path applies when no action entry matches: to the bare command, and
/// to a command whose positional is a value rather than an action
/// (`cleanup <id>`). A command with action entries and no matching one (an
/// unknown action) is held to the union of its entries, and its handler names
/// the bad action.
///
/// Keep in step with `USAGE`: `every_usage_example_passes_flag_validation`
/// fails when a documented flag is missing here.
pub(super) const FLAG_RULES: &[(&str, &[&str])] = &[
    ("readiness", &["--require"]),
    ("worktree-root", &[]),
    ("worktree-root binding plan", &[]),
    ("worktree-root binding apply", &["--confirm"]),
    ("worktree-root recovery plan", &[]),
    ("worktree-root recovery apply", &["--confirm"]),
    (
        "start",
        &[
            "--task",
            "--new",
            "--base",
            "--stack-on",
            "--pull-request",
            "--path",
            "--claim",
            "--agent",
            "--repo-name",
            "--tab-name",
            "--short-name",
            "--ai-provider",
        ],
    ),
    (
        "start-agent",
        &[
            "--task",
            "--cmd",
            "--base",
            "--pull-request",
            "--agent",
            "--repo-name",
            "--tab-name",
            "--short-name",
            "--ai-provider",
        ],
    ),
    (
        "adopt",
        &[
            "--task",
            "--path",
            "--claim",
            "--agent",
            "--repo-name",
            "--tab-name",
            "--short-name",
            "--ai-provider",
            "--reuse",
            "--sync-integration",
            "--replace-stale",
            "--take-over",
            "--allow-main-checkout",
            // `start --adopt` resolves here; the flag only selects the handler.
            "--adopt",
        ],
    ),
    (
        "report capture",
        &[
            "--kind",
            "--title",
            "--session",
            "--include-task",
            "--stdout",
            "--output",
        ],
    ),
    ("report list", &[]),
    ("report show", &[]),
    ("report render", &["--form", "--output"]),
    ("report file", &["--repo", "--confirm"]),
    ("quality-report", &["--repo", "--pr", "--session"]),
    ("issues sub-issue", &["--repo", "--session", "--reason"]),
    (
        "issues apply",
        &["--repo", "--session", "--reason", "--dry-run"],
    ),
    (
        "issues upsert",
        &[
            "--repo",
            "--fingerprint",
            "--title",
            "--body-file",
            "--label",
            "--resolve",
            "--session",
        ],
    ),
    (
        "outcomes report",
        &[
            "--source",
            "--failed",
            "--recovered",
            "--key",
            "--commits",
            "--title",
            "--body-file",
            "--session",
        ],
    ),
    ("external-events ingest", &[]),
    ("external-events list", &["--all"]),
    ("external-events show", &[]),
    (
        "external-events reconcile",
        &["--outcome", "--reason", "--session"],
    ),
    ("reclaim", &[]),
    ("reclaim plan", &["--session", "--full-scan"]),
    ("reclaim apply", &["--confirm", "--session"]),
    (
        "deliveries subscribe",
        &[
            "--watch",
            "--repo-watch",
            "--adapter",
            "--target",
            "--policy",
        ],
    ),
    ("deliveries list", &["--adapter", "--all"]),
    ("deliveries claim", &["--adapter", "--worker", "--seconds"]),
    ("deliveries resolve-tab", &["--session", "--tabs-file"]),
    (
        "deliveries dispatch",
        &["--adapter", "--worker", "--tabs-file", "--seconds"],
    ),
    (
        "deliveries complete",
        &[
            "--id",
            "--worker",
            "--generation",
            "--outcome",
            "--error-code",
        ],
    ),
    ("review plan", &["--base", "--pr", "--repo"]),
    (
        "review run",
        &[
            "--session",
            "--repo",
            "--pr",
            "--base",
            "--tabs-file",
            "--from-provider",
            "--head",
            "--dry-run",
        ],
    ),
    (
        "review tick",
        &[
            "--session",
            "--repo",
            "--pr",
            "--base",
            "--limit",
            "--tabs-file",
            "--from-provider",
            "--dry-run",
        ],
    ),
    (
        "review boundary-check",
        &[
            "--base",
            "--head",
            "--pr",
            "--repo",
            "--label",
            "--worktree-policy",
            "--report-existing",
        ],
    ),
    ("review ledger", &["--repo", "--pr"]),
    (
        "review state",
        &[
            "--repo",
            "--pr",
            "--type",
            "--state",
            "--head",
            "--note",
            "--completed-for-commit",
            "--verdict",
            "--reviewer-provider",
            "--reviewer-model",
        ],
    ),
    (
        "review waive",
        &["--repo", "--pr", "--type", "--head", "--reason", "--agent"],
    ),
    ("review register", &["--session", "--repo", "--pr"]),
    ("review show", &["--session"]),
    ("review request", &["--session"]),
    ("review unlock", &["--session"]),
    (
        "review reassign",
        &["--session", "--to-session", "--reason"],
    ),
    ("review abandon", &["--session", "--reason"]),
    (
        "review-thread reply",
        &[
            "--session",
            "--repo",
            "--pr",
            "--message",
            "--reason",
            "--no-wait",
            "--queue-timeout",
            "--take-over",
        ],
    ),
    (
        "review-thread resolve",
        &[
            "--session",
            "--repo",
            "--pr",
            "--reason",
            "--no-wait",
            "--queue-timeout",
            "--take-over",
        ],
    ),
    ("prepare", &["--session", "--offline", "--wait"]),
    // `status` reads `--offline` and `--wait` only to refuse them by name.
    ("prepare status", &["--session", "--offline", "--wait"]),
    ("console", &[]),
    ("console status", &[]),
    ("console list", &[]),
    ("console plan", &["--allow-parallel"]),
    ("console stop", &["--force", "--dry-run", "--wait"]),
    (
        "console run",
        &["--wait", "--allow-parallel", "--cleanup-command", "--"],
    ),
    ("resources plan", &["--wait", "--grant-out"]),
    ("resources explain", &["--wait", "--grant-out"]),
    (
        "resources pressure",
        &["--reclaim-mcp", "--idle-hours", "--apply"],
    ),
    ("resources acquire", &["--wait", "--grant-out"]),
    ("resources run", &["--wait", "--cleanup-command", "--"]),
    (
        "resources artifact-run",
        &["--session", "--wait", "--cleanup-command", "--"],
    ),
    ("resources renew", &["--ttl"]),
    ("resources release", &["--ttl"]),
    ("resources list", &["--all"]),
    ("resources reap", &["--dry-run"]),
    ("resources reconcile", &["--confirm"]),
    ("agents", &[]),
    ("owners", &["--commits", "--path"]),
    ("leases", &["--session"]),
    ("leases claim", &["--session", "--ttl"]),
    ("leases plan", &["--session"]),
    ("leases export", &["--session", "--entry", "--limit"]),
    ("leases release", &["--session"]),
    ("leases request-release", &["--session", "--reason"]),
    ("leases ack", &["--session"]),
    ("leases decline", &["--session", "--reason"]),
    ("leases wait", &["--session", "--timeout"]),
    ("ownership", &[]),
    ("ownership list", &[]),
    ("ownership claim", &["--session", "--reason"]),
    ("ownership release", &["--session"]),
    (
        "exec",
        &["--session", "--non-interactive", "--timeout", "--"],
    ),
    (
        "commit",
        &["--session", "--non-interactive", "--timeout", "--"],
    ),
    ("exec-status", &["--session", "--receipt", "--limit"]),
    (
        "git",
        &[
            "--session",
            "--repo",
            "--scope",
            "--effect",
            "--reason",
            "--destructive",
            "--cross-session",
            "--no-wait",
            "--queue-timeout",
            "--take-over",
            "--",
        ],
    ),
    (
        "gh",
        &[
            "--session",
            "--repo",
            "--scope",
            "--effect",
            "--reason",
            "--destructive",
            "--cross-session",
            "--ref-write-acknowledged",
            "--no-wait",
            "--queue-timeout",
            "--take-over",
            "--",
        ],
    ),
    (
        "merge-chain",
        &[
            "--session",
            "--repo",
            "--reason",
            "--merge-method",
            "--poll-seconds",
            "--checks-timeout",
            "--main-timeout",
            "--dispatch-after",
            "--gates-workflow",
            "--dry-run",
        ],
    ),
    (
        "operations",
        &[
            "--limit",
            "--before",
            "--session",
            "--status",
            "--repo",
            "--provider",
        ],
    ),
    (
        "operations list",
        &[
            "--limit",
            "--before",
            "--session",
            "--status",
            "--repo",
            "--provider",
        ],
    ),
    ("operations show", &[]),
    ("operations stats", &["--repo", "--limit"]),
    (
        "operations reconcile",
        &["--operation", "--outcome", "--inspect-remote", "--reason"],
    ),
    ("blockers", &[]),
    ("unblock", &["--outcome", "--reason", "--confirm"]),
    ("advisories list", &["--all"]),
    ("advisories show", &[]),
    ("advisories ack", &[]),
    ("advisories suppress", &[]),
    ("advisories metrics", &[]),
    ("exposures plan", &[]),
    ("exposures apply", &["--session", "--confirm"]),
    ("main-checkout rescue", &["--apply", "--fetch"]),
    (
        "note send",
        &[
            "--session",
            "--from",
            "--to-session",
            "--message",
            "--fingerprint",
        ],
    ),
    ("note list", &["--session"]),
    ("note ack", &["--session", "--id", "--automation-id"]),
    ("gates draft", &[]),
    ("gates validate", &[]),
    (
        "gates doctor",
        &["--probe", "--only", "--session", "--all", "--no-cache"],
    ),
    ("gates incidents list", &[]),
    ("gates incidents confirm", &["--session", "--pr"]),
    ("gates incidents resolve", &[]),
    ("gates incidents handoff", &["--session", "--reason"]),
    ("gates manifest", &["--head"]),
    ("gates scope", &["--base", "--head"]),
    ("gates affected", &["--session", "--timings"]),
    ("gates semantic", &["--session"]),
    ("gates run", &["--session", "--all", "--only", "--no-cache"]),
    ("gates pre-push", &["--session", "--all", "--no-cache"]),
    ("hooks install", &[]),
    ("hooks uninstall", &[]),
    ("hooks status", &[]),
    ("hooks snippet", &[]),
    ("hooks pre-commit", &[]),
    ("hooks post-commit", &[]),
    ("hooks pre-push", &[]),
    ("trust", &["--repo"]),
    ("trust status", &["--repo"]),
    (
        "pr check",
        &["--target", "--pr", "--agent", "--dispatch", "--cmd"],
    ),
    ("watch pr monitoring", &["--session"]),
    (
        "watch pr start",
        &["--session", "--repo", "--pr", "--events", "--seconds"],
    ),
    ("watch pr list", &["--all"]),
    ("watch pr show", &["--id"]),
    ("watch pr poll", &["--id"]),
    ("watch pr pause", &["--id"]),
    ("watch pr resume", &["--id"]),
    ("watch pr stop", &["--id"]),
    ("watch pr tick", &["--limit"]),
    ("watch pr service plan", &["--broker-bin", "--seconds"]),
    (
        "watch pr service install",
        &["--broker-bin", "--seconds", "--confirm"],
    ),
    ("watch pr service activate", &["--confirm"]),
    ("watch pr service deactivate", &["--confirm"]),
    ("watch pr service status", &[]),
    ("watch pr batches", &["--id", "--all"]),
    ("watch pr ack", &["--id", "--outcome", "--reason"]),
    (
        "watch repo start",
        &[
            "--session",
            "--repo",
            "--events",
            "--include-drafts",
            "--include-existing",
            "--exclude-authors",
            "--auto-watch",
            "--seconds",
        ],
    ),
    ("watch repo list", &["--all"]),
    ("watch repo show", &["--id"]),
    ("watch repo events", &["--id"]),
    ("watch repo pause", &["--id"]),
    ("watch repo resume", &["--id"]),
    ("watch repo stop", &["--id"]),
    (
        "submit",
        &["--session", "--no-cache", "--verify-only", "--take-over"],
    ),
    (
        "push",
        &["--session", "--pr", "--open-pr", "--take-over", "--plan"],
    ),
    (
        "advance",
        &[
            "--session",
            "--pr",
            "--open-pr",
            "--preverify",
            "--take-over",
        ],
    ),
    ("sync", &["--session", "--take-over", "--unstack", "--all"]),
    ("repair", &["--session"]),
    ("checkpoint plan", &["--session"]),
    ("checkpoint apply", &["--session", "--confirm"]),
    // Bare `queue` reads `--limit` and `--before` only to refuse them by name.
    ("queue", &["--active", "--limit", "--before"]),
    ("queue history", &["--limit", "--before"]),
    (
        "integration reconcile",
        &[
            "--upstream",
            "--resolution-file",
            "--write-resolution-template",
            "--dry-run",
            "--apply",
            "--confirm",
        ],
    ),
    (
        "status",
        &[
            "--summary",
            "--refresh",
            "--compact",
            "--full",
            "--session",
            "--session-view",
            "--since-revision",
        ],
    ),
    ("events", &["--since", "--kind", "--follow", "--session"]),
    ("events prune", &["--keep-days"]),
    ("metrics", &["--window", "--format", "--scorecard"]),
    ("proof plan", &["--session", "--base", "--head"]),
    (
        "proof run",
        &["--session", "--base", "--head", "--detach", "--dry-run"],
    ),
    ("proof check", &["--head"]),
    ("proof status", &["--session", "--head"]),
    ("proof stats", &["--window", "--lane"]),
    ("proof project", &["--head", "--detach"]),
    ("proof comment", &["--session", "--pr"]),
    ("train", &[]),
    (
        "insights",
        &["--days", "--session-limit", "--pull-request-limit"],
    ),
    ("doctor", &["--fix-version"]),
    ("doctor plan", &[]),
    ("doctor apply", &["--confirm"]),
    ("quick-test", &["--chau7", "--with-gate"]),
    ("verify-loop", &[]),
    ("e2e", &[]),
    ("init", &[]),
    ("certify", &[]),
    ("scaffold", &[]),
    ("handoff", &["--session", "--worktree"]),
    (
        "finish",
        &[
            "--session",
            "--keep-worktree",
            "--abandon",
            "--reason",
            "--take-over",
            "--timeout",
        ],
    ),
    (
        "close",
        &[
            "--session",
            "--abandon",
            "--reason",
            "--take-over",
            "--duplicate-of",
        ],
    ),
    ("heartbeat", &["--session"]),
    ("task", &["--session", "--set", "--take-over"]),
    (
        "cleanup",
        &[
            "--force",
            "--all-cleaned",
            "--closed-before-ms",
            "--after-session",
            "--limit",
            "--apply",
            "--confirm",
            "--dry-run",
            "--detail",
        ],
    ),
    ("cleanup audit", &["--detail", "--repo"]),
    ("cleanup jj-workspaces", &["--repo"]),
    (
        "cleanup resolve",
        &[
            "--archive",
            "--confirm",
            "--batch",
            "--allow-adopted",
            "--retire",
            "--archive-ignored-directories",
        ],
    ),
    ("representation scan", &["--session"]),
    ("representation status", &["--session"]),
    ("representation record", &["--session", "--confirm"]),
    // `plan` reads `--confirm` only to refuse it by name.
    (
        "gc plan",
        &[
            "--detail",
            "--confirm",
            "--include-active-gate-cache",
            "--exclude-orphans",
            "--full-scan",
            "--service-directory",
            "--request-key",
            "--deadline-ms",
        ],
    ),
    (
        "gc apply",
        &[
            "--confirm",
            "--include-active-gate-cache",
            "--exclude-orphans",
            "--full-scan",
        ],
    ),
    ("gc artifact-use reconcile-all", &["--apply"]),
    ("gc artifact-use reconcile plan", &["--confirm"]),
    ("gc artifact-use reconcile apply", &["--confirm"]),
    ("gc abandon", &["--confirm"]),
    ("gc forget-abandoned", &["--confirm"]),
    ("gc sweep", &[]),
    ("gc remote-branches plan", &["--limit"]),
    ("gc trash drain", &["--max-minutes"]),
    ("gc service plan", &[]),
    ("gc service install", &["--confirm"]),
    ("gc service status", &[]),
    ("gc service refresh", &[]),
    ("gc service activate", &["--confirm"]),
    ("gc service deactivate", &["--confirm"]),
    ("gc service uninstall", &["--confirm"]),
    ("gc __continue-artifacts", &[]),
    ("gc __trash-catchup", &[]),
    ("gc __retire-lane", &[]),
    ("worktrees", &["--measure"]),
    ("storage", &["--detail", "--confirm"]),
    ("storage plan", &["--detail", "--confirm"]),
    ("storage apply", &["--confirm"]),
    ("storage attribute", &["--apply"]),
    ("storage identity plan", &[]),
    ("storage identity apply", &["--confirm"]),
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
