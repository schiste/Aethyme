//! The public and advanced verbs.

use super::*;

/// The verbs `aethyme broker --help` lists.
pub const PUBLIC_VERBS: &[(&str, &str)] = &[
    (
        "start",
        "create an isolated worktree + session, or adopt/reuse an existing one",
    ),
    (
        "status",
        "sessions, overlaps, queue and integration; readiness and doctor views",
    ),
    (
        "metrics",
        "optimization metrics for session, train, rebase and conflict telemetry",
    ),
    ("task", "show or update what a session is working on"),
    ("submit", "simulate and gate a session; preparation"),
    (
        "train",
        "assemble verified JJ sessions into one auditable pull request",
    ),
    (
        "advance",
        "prepare and validate the session, then publish its committed head",
    ),
    (
        "push",
        "publish this session's own branch as you work; --pr opens a draft PR",
    ),
    (
        "commit",
        "commit session-owned changes locally while hooks run outside the repository lock",
    ),
    (
        "sync",
        "catch this session up to the latest default branch when it is safe",
    ),
    (
        "finish",
        "close sessions; reclaim ignored build output or clean up retained checkouts",
    ),
    ("unblock", "list current blockers, or clear one by id"),
    (
        "gc",
        "reviewed plan/apply cleanup: retention, build output, storage, resources",
    ),
];

/// Sub-forms of a public verb that dispatch to an older implementation:
/// `(verb, word, internal command words)`.
pub(super) const MERGED_FORMS: &[(&str, &str, &[&str])] = &[
    ("status", "readiness", &["readiness"]),
    ("status", "doctor", &["doctor"]),
    ("submit", "prepare", &["prepare"]),
    ("finish", "close", &["close"]),
    ("finish", "cleanup", &["cleanup"]),
    ("gc", "reclaim", &["reclaim"]),
    ("gc", "storage", &["storage"]),
    ("gc", "reap", &["resources", "reap"]),
];

/// The `(verb, word)` sub-forms public verbs accept, such as `("gc", "reclaim")`.
/// Exposed so surface tests enumerate the forms instead of copying them.
pub fn public_forms() -> impl Iterator<Item = (&'static str, &'static str)> {
    MERGED_FORMS.iter().map(|(verb, word, _)| (*verb, *word))
}

/// Verbs reachable as `aethyme broker advanced <verb>`, with the one-line
/// summary `broker advanced --help` prints.
pub const ADVANCED_VERBS: &[(&str, &str)] = &[
    (
        "service",
        "explicit opt-in foreground service and health requests",
    ),
    (
        "leases",
        "inspect, claim, plan, export or release path ownership",
    ),
    (
        "ownership",
        "claim, list or release a named operation such as a release",
    ),
    ("git", "run Git through the durable operation coordinator"),
    ("gh", "run GitHub CLI through the same coordinator"),
    (
        "heartbeat",
        "renew the exact current holder's lease during quiet task work",
    ),
    (
        "merge-chain",
        "land pull requests in order, each verified on its merge commit",
    ),
    (
        "operations",
        "inspect or reconcile the remote-operation journal",
    ),
    (
        "exec",
        "run a command in a session worktree under the dirty-path guard",
    ),
    (
        "exec-status",
        "inspect a guarded-exec receipt without signaling or reconciling processes",
    ),
    ("review", "plan, run, record and route pull request reviews"),
    (
        "review-thread",
        "reply to or resolve one inline pull request review thread",
    ),
    ("gates", "validate, draft, scope, run and diagnose gates"),
    ("hooks", "install, remove or inspect the managed git hooks"),
    (
        "trust",
        "approve this repository's gate and prepare commands",
    ),
    (
        "agents",
        "list live sessions with activity-derived liveness",
    ),
    (
        "owners",
        "name the sessions behind landed commits, with liveness",
    ),
    ("handoff", "read a finished session's persisted handoff"),
    ("queue", "show the merge queue"),
    (
        "integration",
        "reconcile the integration branch with a fetched upstream",
    ),
    (
        "representation",
        "prove a session's work already landed on main",
    ),
    (
        "checkpoint",
        "recover a session whose checkpoint was rewritten",
    ),
    (
        "repair",
        "apply the documented recovery for a submit conflict",
    ),
    (
        "resources",
        "plan, acquire, run and release host-wide resources",
    ),
    (
        "console",
        "run a dev server under the repository's console mode",
    ),
    (
        "advisories",
        "list, show, acknowledge or suppress advisories",
    ),
    (
        "exposures",
        "reconcile exposures against the remote default branch",
    ),
    (
        "main-graph",
        "build or inspect the default branch's import/test/doc map",
    ),
    (
        "proof",
        "plan, run, gate and measure budgeted proofs of changed symbols",
    ),
    (
        "main-checkout",
        "rescue a stuck primary checkout: save all local work, then move it",
    ),
    ("note", "send and acknowledge notes between live sessions"),
    ("watch", "metadata-only pull request watches"),
    (
        "deliveries",
        "the durable delivery outbox for watch adapters",
    ),
    ("pr", "check pull request state"),
    ("report", "capture, render and file diagnostic reports"),
    ("quality-report", "publish a quality report as a PR summary"),
    (
        "issues",
        "one issue per automation outcome, opened, updated and closed",
    ),
    (
        "outcomes",
        "report an automation's failure or recovery to its declared rule",
    ),
    (
        "external-events",
        "ingest and reconcile normalized external events",
    ),
    ("events", "show or prune the append-only event log"),
    ("metrics", "cost/benefit accounting from local telemetry"),
    (
        "insights",
        "session funnel, time-to-land and gate reliability from local history",
    ),
    (
        "worktree-root",
        "resolve, bind or recover the external worktree root",
    ),
    ("worktrees", "list broker-owned worktrees"),
    ("scaffold", "deterministic only-if-missing broker setup"),
    ("quick-test", "disposable first-run smoke test"),
    (
        "verify-loop",
        "end-to-end broker verification for operators",
    ),
    (
        "check-contract",
        "cross-process contract gate (CI entry point)",
    ),
];

/// Internal entry points invoked by installed hook shims, CI, and other
/// binaries (`update` runs a staged binary's `broker quick-test`, which may be
/// older or newer than this one). Their spelling lives outside this binary's
/// control, so it is permanent: they never warn and are never removed.
pub(super) fn is_machine_entry_point(args: &[String]) -> bool {
    match args.first().map(String::as_str) {
        Some("check-contract" | "quick-test") => true,
        Some("hooks") => matches!(
            args.get(1).map(String::as_str),
            Some("pre-commit" | "post-commit" | "pre-push")
        ),
        _ => false,
    }
}
