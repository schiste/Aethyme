//! Which commands a finite task lease covers.

use super::*;

/// Commands with an existing session ownership or active-work protocol renew
/// the holder lease. Read-only polling stays observation-only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TaskLeaseCommandClass {
    /// Read-only inspection must not extend the lease or downgrade it.
    ObservationOnly,
    /// Existing command protocols leave durable witnesses for child use.
    GuardedWork,
    /// Known session work without a child-lifetime witness drops finite
    /// expiry authority before it starts.
    OtherWork,
    /// A read that may still write broker bookkeeping (lease refresh,
    /// advisory delivery), so it keeps a writable open, but starts no work
    /// for the session: a finite task lease neither refuses, renews nor
    /// downgrades it, whoever runs it.
    SessionRead,
    /// Administrative cleanup acts on an already-closed session and must not
    /// be rejected by the open-session admission fence or renew its task lease.
    ClosedSessionAdministration,
    /// Invalid command names never reach a handler and cannot use a session.
    NoSessionWork,
}

pub(super) fn task_lease_command_class(subcommand: &str, parsed: &Parsed) -> TaskLeaseCommandClass {
    let action = parsed.positional.first().map(String::as_str);
    let nested_action = parsed.positional.get(1).map(String::as_str);
    if sessionless_automation_command(subcommand, parsed)
        || gc_service_administration(subcommand, parsed)
    {
        return TaskLeaseCommandClass::NoSessionWork;
    }
    match subcommand {
        "prepare" if action == Some("status") => TaskLeaseCommandClass::ObservationOnly,
        // A push plan reads the remote branch and pushes nothing.
        "push" if parsed.push_plan => TaskLeaseCommandClass::ObservationOnly,
        "leases" if matches!(action, None | Some("plan" | "explain" | "export")) => {
            TaskLeaseCommandClass::ObservationOnly
        }
        "note" if action == Some("list") => TaskLeaseCommandClass::ObservationOnly,
        "ownership" if matches!(action, None | Some("list")) => {
            TaskLeaseCommandClass::ObservationOnly
        }
        "hooks" if matches!(action, Some("status" | "snippet")) => {
            TaskLeaseCommandClass::ObservationOnly
        }
        "review" if action == Some("show") => TaskLeaseCommandClass::ObservationOnly,
        "representation" if matches!(action, None | Some("scan" | "status")) => {
            TaskLeaseCommandClass::ObservationOnly
        }
        "cleanup"
            if matches!(action, Some("audit" | "jj-workspaces"))
                || (parsed.all_cleaned && !parsed.apply) =>
        {
            TaskLeaseCommandClass::ObservationOnly
        }
        "cleanup" => TaskLeaseCommandClass::ClosedSessionAdministration,
        "operations" if matches!(action, None | Some("list" | "show")) => {
            TaskLeaseCommandClass::ObservationOnly
        }
        "operations" if action == Some("stats") => TaskLeaseCommandClass::ObservationOnly,
        "gates" if matches!(action, Some("status" | "manifest" | "scope")) => {
            TaskLeaseCommandClass::ObservationOnly
        }
        "gates" if action == Some("incidents") && nested_action == Some("list") => {
            TaskLeaseCommandClass::ObservationOnly
        }
        "events" if action != Some("prune") => TaskLeaseCommandClass::ObservationOnly,
        "external-events" if matches!(action, Some("list" | "show")) => {
            TaskLeaseCommandClass::ObservationOnly
        }
        "report"
            if matches!(action, Some("list" | "show"))
                || (action == Some("render") && parsed.output.is_none()) =>
        {
            TaskLeaseCommandClass::ObservationOnly
        }
        "quality-report" if action == Some("plan") => TaskLeaseCommandClass::ObservationOnly,
        "deliveries" if action == Some("list") => TaskLeaseCommandClass::ObservationOnly,
        "watch"
            if (matches!(action, Some("pr" | "repo"))
                && matches!(nested_action, Some("list" | "show" | "events" | "batches")))
                || (action == Some("pr")
                    && nested_action == Some("monitoring")
                    && parsed.positional.get(2).map(String::as_str) == Some("status"))
                || (action == Some("pr")
                    && nested_action == Some("service")
                    && matches!(
                        parsed.positional.get(2).map(String::as_str),
                        Some("plan" | "status")
                    )) =>
        {
            TaskLeaseCommandClass::ObservationOnly
        }
        "handoff" | "metrics" | "insights" | "blockers" | "exec-status" | "queue" | "worktrees"
        | "owners" => TaskLeaseCommandClass::ObservationOnly,
        "reclaim" if action == Some("plan") => TaskLeaseCommandClass::ObservationOnly,
        "reclaim" => TaskLeaseCommandClass::OtherWork,
        "gc" if action == Some("plan") => TaskLeaseCommandClass::ObservationOnly,
        _ if session_read_command(subcommand, parsed) => TaskLeaseCommandClass::SessionRead,
        "advance" | "heartbeat" | "commit" | "exec" | "gh" | "git" | "prepare" | "push"
        | "submit" | "sync" | "train" => TaskLeaseCommandClass::GuardedWork,
        "gates" if matches!(action, Some("run" | "pre-push")) => TaskLeaseCommandClass::GuardedWork,
        "resources" if action == Some("artifact-run") => TaskLeaseCommandClass::GuardedWork,
        "leases"
            if matches!(
                action,
                Some("claim" | "release" | "request-release" | "ack" | "decline" | "wait")
            ) =>
        {
            TaskLeaseCommandClass::GuardedWork
        }
        "note" if matches!(action, Some("send" | "ack")) => TaskLeaseCommandClass::GuardedWork,
        "task" if parsed.task.is_some() => TaskLeaseCommandClass::GuardedWork,
        "task" => TaskLeaseCommandClass::ObservationOnly,
        "ownership" if matches!(action, Some("claim" | "release")) => {
            TaskLeaseCommandClass::GuardedWork
        }
        "status" | "readiness" | "worktree-root" | "adopt" | "start" | "start-agent" | "report"
        | "quality-report" | "external-events" | "deliveries" | "review" | "review-thread"
        | "console" | "resources" | "agents" | "ownership" | "merge-chain" | "advisories"
        | "exposures" | "main-checkout" | "main-graph" | "note" | "operations" | "gates"
        | "watch" | "pr" | "hooks" | "finish" | "close" | "gc" | "storage" | "unblock"
        | "doctor" | "quick-test" | "trust" | "verify-loop" | "e2e" | "init" | "certify"
        | "scaffold" | "checkpoint" | "integration" | "events" => TaskLeaseCommandClass::OtherWork,
        _ => TaskLeaseCommandClass::NoSessionWork,
    }
}

/// Reads that keep a writable broker open but act for no session: status,
/// the agent and host-resource inventories, and the plan/status forms of
/// otherwise state-changing commands. An agent asking what is going on must
/// never be told a task lease forbids it; that read as a block on repositories
/// where every path lease is advisory.
fn session_read_command(subcommand: &str, parsed: &Parsed) -> bool {
    let action = parsed.positional.first().map(String::as_str);
    match subcommand {
        "status" | "agents" | "readiness" => true,
        "resources" => {
            matches!(action, Some("list" | "plan" | "explain"))
                || (action == Some("pressure") && !parsed.apply)
        }
        "console" => matches!(action, None | Some("status" | "list")),
        "advisories" => action == Some("list"),
        "exposures" | "checkpoint" => action == Some("plan"),
        "main-checkout" => action == Some("rescue") && !parsed.apply,
        "main-graph" => action == Some("status"),
        "doctor" => (action.is_none() && !parsed.fix_version) || action == Some("plan"),
        "worktree-root" | "storage" => {
            action.is_none() || (subcommand == "storage" && action == Some("plan"))
        }
        "trust" => action == Some("status"),
        "merge-chain" => parsed.dry_run,
        "integration" => {
            action == Some("reconcile")
                && !parsed.apply
                && parsed.write_resolution_template.is_none()
        }
        _ => false,
    }
}

/// Commands an automation runs for itself, without a session. The cwd may
/// still be a registered session's worktree, so they must not renew that
/// session's task lease or mark its advisories delivered. They still write,
/// so they are not observation-only.
pub(super) fn sessionless_automation_command(subcommand: &str, parsed: &Parsed) -> bool {
    subcommand == "note"
        && parsed.positional.first().map(String::as_str) == Some("send")
        && parsed.note_from.is_some()
}

/// `gc service …` administers this repository's scheduled GC service, not a
/// session's work, and a routine `broker status` may start `gc service
/// status` in a detached child from the main checkout. So none of its actions
/// surfaces (and marks delivered) a session's advisories, opens the broker
/// store writable to do so, or renews or downgrades a session's task lease.
pub(super) fn gc_service_administration(subcommand: &str, parsed: &Parsed) -> bool {
    subcommand == "gc" && parsed.positional.first().map(String::as_str) == Some("service")
}
