//! Which compatibility capability and surface a command line has.

use super::*;

impl<'a> ParsedCommand<'a> {
    pub(super) fn parse(args: &'a [String]) -> Option<Self> {
        let (name, tail) = args.split_first()?;
        let (compatibility_capability, invocation_surface) = match name.as_str() {
            // Contract checking only reads the Git diff and the consumers
            // registry.  It must not perform the repository compatibility
            // preflight, because that preflight is allowed to inspect broker
            // state and this gate runs an unpromoted tree-built binary.
            "broker" if tail.first().map(String::as_str) == Some("check-contract") => (None, None),
            // Host-local health transport does not consume repository schemas
            // and must not trigger upgrades or broker startup maintenance.
            "broker" if tail.first().map(String::as_str) == Some("service") => (None, None),
            "broker" => (
                Some(broker_command_capability(tail)),
                Some(broker_invocation_surface(tail)),
            ),
            "upgrade" => (
                Some(repository_upgrade::CommandCapability::Upgrade),
                Some(repository_upgrade::InvocationSurface::UpgradeCommand),
            ),
            // I1 preserves the previous enforcement boundary: repository
            // compatibility gates broker commands, while other top-level
            // commands retain their existing behavior.
            _ => (None, None),
        };
        Some(Self {
            name,
            args: tail,
            compatibility_capability,
            invocation_surface,
        })
    }
}

fn broker_invocation_surface(args: &[String]) -> repository_upgrade::InvocationSurface {
    use repository_upgrade::InvocationSurface;

    match (
        args.first().map(String::as_str),
        args.get(1).map(String::as_str),
    ) {
        (Some("hooks"), Some("pre-commit" | "post-commit")) => InvocationSurface::Hook,
        (Some("git" | "gh" | "merge-chain" | "operations"), _) => {
            InvocationSurface::CoordinatedOperation
        }
        _ => InvocationSurface::BrokerCommand,
    }
}

fn broker_command_capability(args: &[String]) -> repository_upgrade::CommandCapability {
    use repository_upgrade::CommandCapability;

    let subcommand = args.first().map(String::as_str);
    let nested = args.get(1).map(String::as_str);
    match (subcommand, nested) {
        (Some("readiness"), Some("apply")) => CommandCapability::Upgrade,
        (Some("readiness"), Some("recover")) => CommandCapability::RecoveryWrite,
        (Some("start" | "start-agent"), _) => CommandCapability::NewSession,
        (Some("adopt"), _) => CommandCapability::NewSession,
        (Some("submit" | "push" | "sync" | "exec" | "repair"), _) => {
            CommandCapability::SessionContinuation
        }
        (Some("hooks"), Some("pre-commit")) => CommandCapability::ManagedPreCommit,
        (Some("hooks"), Some("post-commit")) => CommandCapability::SessionContinuation,
        (Some("leases" | "ownership"), Some("claim" | "release")) => {
            CommandCapability::SessionContinuation
        }
        (Some("gates"), Some("run" | "pre-push" | "affected" | "semantic")) => {
            CommandCapability::SessionContinuation
        }
        (Some("close" | "finish" | "git" | "gh" | "merge-chain" | "cleanup"), _) => {
            CommandCapability::RecoveryWrite
        }
        (Some("storage"), Some("apply")) => CommandCapability::RecoveryWrite,
        (Some("gc"), Some("abandon" | "forget-abandoned")) => CommandCapability::RecoveryWrite,
        (Some("storage"), Some("identity")) if args.get(2).map(String::as_str) == Some("apply") => {
            CommandCapability::RecoveryWrite
        }
        // Trust writes only host state, and it is how a refused repository
        // recovers, so compatibility policy must not stand in its way.
        (Some("trust"), Some("status")) => CommandCapability::DiagnosticRead,
        (Some("exec-status"), _) => CommandCapability::DiagnosticRead,
        (Some("trust"), _) => CommandCapability::RecoveryWrite,
        (Some("checkpoint"), Some("apply")) => CommandCapability::RecoveryWrite,
        (Some("report"), Some("file")) => CommandCapability::RecoveryWrite,
        (Some("quality-report"), Some("plan")) => CommandCapability::DiagnosticRead,
        (Some("issues"), Some("upsert")) => CommandCapability::SharedMutation,
        (Some("operations" | "resources"), Some("reconcile"))
        | (Some("advisories"), Some("ack")) => CommandCapability::RecoveryWrite,
        (Some("external-events"), Some("ingest" | "reconcile")) => {
            CommandCapability::SharedMutation
        }
        (Some("deliveries"), Some("subscribe" | "claim" | "complete")) => {
            CommandCapability::SharedMutation
        }
        (Some("deliveries"), Some("list")) => CommandCapability::DiagnosticRead,
        (Some("watch"), Some("pr"))
            if matches!(
                args.get(2).map(String::as_str),
                Some("start" | "poll" | "ack" | "pause" | "resume" | "stop")
            ) =>
        {
            CommandCapability::SessionContinuation
        }
        (Some("watch"), Some("pr"))
            if matches!(
                args.get(2).map(String::as_str),
                Some("list" | "show" | "batches")
            ) =>
        {
            CommandCapability::DiagnosticRead
        }
        (Some("review"), Some("register" | "request" | "unlock")) => {
            CommandCapability::SharedMutation
        }
        (Some("integration"), Some("reconcile")) if args.iter().any(|arg| arg == "--apply") => {
            CommandCapability::RecoveryWrite
        }
        (Some("checkpoint"), Some("plan"))
        | (Some("integration"), Some("reconcile"))
        | (Some("leases" | "ownership"), _)
        | (Some("resources"), Some("plan" | "list"))
        | (Some("gates"), Some("validate"))
        | (Some("report"), Some("capture" | "list" | "show" | "render"))
        | (Some("hooks"), Some("status"))
        | (Some("operations"), _)
        | (Some("advisories"), Some("list" | "show"))
        | (Some("external-events"), Some("list" | "show"))
        | (Some("review"), Some("show"))
        | (
            Some(
                "handoff" | "queue" | "status" | "agents" | "metrics" | "insights" | "certify"
                | "readiness" | "worktree-root" | "storage",
            ),
            _,
        )
        | (Some("events"), _)
            if nested != Some("prune") =>
        {
            CommandCapability::DiagnosticRead
        }
        _ => CommandCapability::SharedMutation,
    }
}

pub(super) fn eligible_pinned_session_contract(
    cwd: &Path,
    args: &[String],
) -> Option<aethyme_broker::RepositoryContract> {
    let checkout = aethyme_broker::GitRepo::discover(cwd).ok()?;
    let main_root = checkout.main_root().ok()?;
    if !main_root.join(aethyme_broker::BROKER_DB_RELPATH).is_file() {
        return None;
    }
    let mut broker = aethyme_broker::Broker::open_for_compatibility_backfill(cwd).ok()?;
    let explicit_session = args
        .windows(2)
        .find(|pair| pair[0] == "--session")
        .and_then(|pair| pair[1].parse::<i64>().ok());
    let session = if let Some(session_id) = explicit_session {
        broker.store().session(session_id).ok()?
    } else {
        let worktree = checkout.root().to_string_lossy();
        broker.store().session_for_worktree(&worktree).ok()??
    };
    matches!(
        session.status,
        aethyme_broker::SessionStatus::Active
            | aethyme_broker::SessionStatus::Idle
            | aethyme_broker::SessionStatus::Stale
    )
    .then_some(session.repository_contract)
    .flatten()
}
