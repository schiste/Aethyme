//! The allowlisted command label.

/// Safe-by-construction command telemetry: the label is built ONLY from
/// an allowlist of known subcommand words, so positional values (paths,
/// session ids, task text) can never leak into the metrics file. Best
/// effort — any failure is silently ignored.
pub(in super::super) const KNOWN_COMMAND_WORDS: &[&str] = &[
    "hook",
    "SessionStart",
    "UserPromptSubmit",
    "PreToolUse",
    "PostToolUse",
    "Stop",
    "adopt",
    "task",
    "commit",
    "start",
    "start-agent",
    "worktree-root",
    "exec",
    "exec-status",
    "git",
    "gh",
    "merge-chain",
    "operations",
    "stats",
    "blockers",
    "unblock",
    "advisories",
    "exposures",
    "note",
    "send",
    "list",
    "ack",
    "reconcile",
    "agents",
    "owners",
    "leases",
    "ownership",
    "export",
    "main-graph",
    "build",
    "proof",
    "resources",
    "console",
    "prepare",
    "claim",
    "release",
    "gates",
    "draft",
    "validate",
    "manifest",
    "scope",
    "affected",
    "semantic",
    "run",
    "pre-push",
    "hooks",
    "install",
    "uninstall",
    "pre-commit",
    "post-commit",
    "pr",
    "check",
    "submit",
    "advance",
    "push",
    "sync",
    "repair",
    "checkpoint",
    "representation",
    "scan",
    "record",
    "apply",
    "queue",
    "plan",
    "sync-integration",
    "no-cache",
    "integration",
    "status",
    "events",
    "prune",
    "metrics",
    "insights",
    "doctor",
    "quick-test",
    "trust",
    "verify-loop",
    "e2e",
    "finish",
    // `finish close` resolves to `close` before a label is built. Without
    // the word here every state-only close went unrecorded, which hid the
    // lifecycle that leaves a whole checkout behind per task.
    "close",
    "handoff",
    "report",
    "external-events",
    "deliveries",
    "subscribe",
    "complete",
    "review",
    "register",
    "request",
    "unlock",
    "reassign",
    "abandon",
    "ingest",
    "capture",
    "cleanup",
    "gc",
    // `gc __trash-catchup` (the worker's trash catch-up lane process) and
    // `gc trash drain`.
    "__trash-catchup",
    // `gc __retire-lane` (the worker's checkout retirement lane process).
    "__retire-lane",
    // The detached worker and the scheduled or operator sweep: until
    // 2026-12-22 both were labelled `gc`.
    "__continue-artifacts",
    // `gc __check-due`: the worker admission an ordinary open claimed.
    "__check-due",
    "sweep",
    "trash",
    "storage",
    // `gc reclaim` resolves to `reclaim`. A plan attaches its phase timings
    // and counts, which is what records it; see `command_records_metric`.
    "reclaim",
    "certify",
    "readiness",
    "scaffold",
    "init",
];

fn known_command_word(word: &str) -> bool {
    KNOWN_COMMAND_WORDS.contains(&word)
        || super::super::surface::PUBLIC_VERBS
            .iter()
            .chain(super::super::surface::ADVANCED_VERBS)
            .any(|(name, _)| *name == word)
}

pub(in super::super) fn safe_command_surface(args: &[String]) -> Option<String> {
    let first = args.first()?.as_str();
    if !known_command_word(first) {
        return None;
    }
    let mut words = vec![first];
    if let Some(second) = args.get(1).map(String::as_str)
        && known_command_word(second)
    {
        words.push(second);
    }
    Some(words.join("."))
}
