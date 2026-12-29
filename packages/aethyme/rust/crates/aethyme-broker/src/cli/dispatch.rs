//! Dispatching a parsed command to its handler.

use super::*;

pub(super) fn run_inner(args: &[String], mode: &CompatibilityMode) -> Result<(), UsageError> {
    let Some(subcommand) = args.first() else {
        return Err(UsageError::Help);
    };
    // Publication commands use `--pr` as a switch. Other commands use a
    // pull-request number. Normalize the switch before shared parsing.
    let rest: Vec<String> = if matches!(subcommand.as_str(), "push" | "advance") {
        let separator = args
            .iter()
            .position(|arg| arg == "--")
            .unwrap_or(args.len());
        args[1..]
            .iter()
            .enumerate()
            .map(|(index, arg)| {
                if arg == "--pr" && index + 1 < separator {
                    "--open-pr".to_string()
                } else {
                    arg.clone()
                }
            })
            .collect()
    } else {
        args[1..].to_vec()
    };
    let mut parsed = {
        let _span = crate::phase_telemetry::span("command_arguments_parse");
        parse(&rest).map_err(|error| {
            if subcommand == "operations" && args.get(1).map(String::as_str) == Some("reconcile") {
                match error {
                    UsageError::Message(message)
                        if !message.contains(OPERATIONS_RECONCILE_USAGE) =>
                    {
                        operations_reconcile_error(message)
                    }
                    other => other,
                }
            } else {
                error
            }
        })?
    };
    mark_read_only_snapshot(args, mode, &mut parsed);
    if subcommand == "exec-status" {
        parsed.read_only_snapshot = true;
    }
    // `start` is the one public verb that merges by flag: registering an
    // existing worktree and spawning a process keep their own handlers.
    let subcommand = &match subcommand.as_str() {
        "start" if parsed.adopt || parsed.reuse || parsed.replace_stale => "adopt".to_string(),
        "start" if parsed.cmd.is_some() => "start-agent".to_string(),
        other => other.to_string(),
    };
    // Validate submit's optional exact-candidate requests before
    // advisory delivery or session admission touches broker state.
    enum SubmitMode {
        Direct,
        Queued(i64),
        Batch(crate::merge::BatchRequest),
        Preverify,
    }
    let submit_mode = if subcommand == "submit" {
        match parsed.positional.as_slice() {
            [] => SubmitMode::Direct,
            [action, base, members @ ..] if action == "batch" => SubmitMode::Batch(
                crate::merge::BatchRequest::parse(base, members).ok_or_else(|| {
                    UsageError::Exit {
                        message: "submit batch requires an exact fetched base and two to sixteen distinct session=head pairs".into(),
                        code: crate::exit_status::USAGE,
                    }
                })?,
            ),
            [action, id] if action == "queued" => SubmitMode::Queued(
                id.parse::<i64>().ok().filter(|id| *id > 0).ok_or_else(|| UsageError::Exit {
                    message: "submit queued requires a positive coordinator session ID".into(),
                    code: crate::exit_status::USAGE,
                })?,
            ),
            [action, head, base]
                if action == "preverify"
                    && [head, base].iter().all(|oid| {
                        matches!(oid.len(), 40 | 64)
                            && oid.bytes().all(|byte| byte.is_ascii_hexdigit())
                    }) =>
            {
                SubmitMode::Preverify
            }
            [unknown, ..] => {
                return Err(UsageError::Exit {
                    message: if unknown == "preverify" {
                        "submit preverify requires an exact published head and fetched base object ID".into()
                    } else if unknown == "queued" {
                        "submit queued requires a coordinator session ID".into()
                    } else {
                        surface::unsupported_submit_subcommand(unknown)
                    },
                    code: crate::exit_status::USAGE,
                });
            }
        }
    } else {
        SubmitMode::Direct
    };
    if subcommand == "advance" && !parsed.positional.is_empty() {
        return Err(UsageError::Exit {
            message: "advance takes no positional arguments".into(),
            code: crate::exit_status::USAGE,
        });
    }
    let exec_status_request = if subcommand == "exec-status" {
        Some(validated_exec_status_request(&parsed)?)
    } else {
        None
    };
    // One declarative check replaces the per-flag guards that grew after #285:
    // a flag the subcommand never reads is refused rather than dropped.
    validate_flags(subcommand, &parsed)?;
    if subcommand == "commit" {
        if parsed.read_only_snapshot {
            return Err(read_only_refusal(
                &parsed,
                "broker commit",
                "run it from the live session worktree",
            ));
        }
        if let Some(reason) = crate::git::session_commit_git_environment_refusal() {
            return Err(UsageError::Message(reason.into()));
        }
        crate::broker::validate_session_commit_args(&parsed.exec_command)
            .map_err(UsageError::Message)?;
    }
    let reclaim_action = if subcommand == "reclaim" {
        Some(parse_reclaim_action(&parsed)?)
    } else {
        None
    };
    let task_lease_command = task_lease_command_class(subcommand, &parsed);
    if task_lease_command == TaskLeaseCommandClass::ObservationOnly {
        parsed.read_only_snapshot = true;
    }
    // Resolve through a non-mutating snapshot first, then acquire the exact
    // session guard before advisory delivery, holder admission, or a handler
    // can open mutable broker state and run maintenance.
    let session_operation = if task_lease_command
        == TaskLeaseCommandClass::ClosedSessionAdministration
    {
        None
    } else {
        acquire_session_operation_context(
            &parsed,
            subcommand == "finish" || closed_session_command_reaches_handler(subcommand, &parsed),
            task_lease_command == TaskLeaseCommandClass::SessionRead,
        )?
    };
    if subcommand == "advance" {
        if parsed.read_only_snapshot {
            return Err(read_only_refusal(
                &parsed,
                "broker advance",
                "run it from the live session worktree",
            ));
        }
        parsed.session = parsed
            .session
            .or_else(|| session_operation.as_ref().map(|context| context.session_id));
        if session_operation.is_none() {
            return Err(UsageError::Exit {
                message: "advance requires a live session in this repository".into(),
                code: crate::exit_status::REFUSED,
            });
        }
    }
    surface_command_advisories(subcommand, &parsed);
    // A closed `finish` is an idempotent recovery path, not new work for the
    // session. The guarded snapshot above already established that the row is
    // closed, and its shared operation guard stays held through the handler.
    // Holder admission still applies to open sessions and every other command.
    if matches!(
        subcommand.as_str(),
        "advance" | "submit" | "commit" | "finish"
    ) && aethyme_engine::knowledge_service::switch::explicitly_on(&[
        // Upkeep and approval questions: the repository setting does not ask.
        "AETHYME_KNOWLEDGE_K6",
        "AETHYME_KNOWLEDGE_K6_AUTO",
    ]) && let Some(context) = session_operation.as_ref().filter(|c| c.session_open)
    {
        knowledge_maintenance::check(context);
    }
    let closed_finish_retry = subcommand == "finish"
        && session_operation
            .as_ref()
            .is_some_and(|context| !context.session_open);
    if !closed_finish_retry {
        admit_session_holder(subcommand, &parsed)?;
    }
    let heartbeat = if subcommand == "heartbeat" {
        Some(heartbeat_session_task_lease(session_operation.as_ref())?)
    } else if session_operation
        .as_ref()
        .is_some_and(|context| context.session_open)
        && task_lease_command == TaskLeaseCommandClass::GuardedWork
    {
        if crate::file_lock::session_operation_guard_supported() {
            heartbeat_session_task_lease(session_operation.as_ref())?;
        }
        None
    } else if session_operation
        .as_ref()
        .is_some_and(|context| context.session_open)
        && task_lease_command == TaskLeaseCommandClass::OtherWork
    {
        downgrade_unsupported_session_operation(session_operation.as_ref())?;
        None
    } else {
        if session_operation
            .as_ref()
            .is_some_and(|context| context.session_open)
            && task_lease_command == TaskLeaseCommandClass::SessionRead
        {
            note_task_lease_read_allowed(session_operation.as_ref());
        }
        None
    };

    restore_parked_checkout_for_command(subcommand, &parsed, session_operation.as_ref())?;

    match subcommand.as_str() {
        "readiness" => run_readiness(parsed)?,
        "worktree-root" => run_worktree_root(parsed)?,
        "adopt" => run_adopt(parsed)?,
        "start" => run_start(parsed)?,
        "start-agent" => run_start_agent(parsed)?,
        "report" => run_report(parsed)?,
        "quality-report" => run_quality_report(parsed)?,
        "issues" => run_issues(parsed)?,
        "outcomes" => run_outcomes(parsed)?,
        "external-events" => run_external_events(parsed)?,
        "reclaim" => {
            let action = reclaim_action.ok_or_else(|| {
                UsageError::Message("reclaim action validation was skipped".into())
            })?;
            run_reclaim(parsed, action)?;
        }
        "deliveries" => run_deliveries(parsed)?,
        "review" => run_review(parsed)?,
        "review-thread" => run_review_thread(parsed)?,
        "prepare" => run_prepare(parsed)?,
        "console" => run_console(parsed)?,
        "resources" => run_resources(parsed)?,
        "agents" => run_agents(parsed)?,
        "owners" => run_owners(parsed)?,
        "leases" => run_leases(parsed)?,
        "ownership" => run_ownership(parsed)?,
        "exec" => run_exec(parsed)?,
        "commit" => run_commit(parsed)?,
        "exec-status" => {
            let request = exec_status_request.ok_or_else(|| {
                UsageError::Message("exec-status request validation was skipped".into())
            })?;
            run_exec_status(parsed.json, request)?;
        }
        "git" | "gh" => run_git_gh(parsed, subcommand)?,
        "merge-chain" => run_merge_chain(parsed)?,
        "advisories" => run_advisories(parsed)?,
        "exposures" => run_exposures(parsed)?,
        "main-checkout" => main_checkout::run_main_checkout(parsed)?,
        "main-graph" => main_graph::run_main_graph(parsed)?,
        "proof" => proof::run_proof(parsed)?,
        "note" => run_note(parsed)?,
        "operations" => run_operations(parsed)?,
        "gates" => run_gates(parsed)?,
        "watch" => run_pull_request_watch(parsed)?,
        "pr" => run_pr(parsed)?,
        "hooks" => run_hooks(parsed)?,
        "submit" => match submit_mode {
            SubmitMode::Direct => run_submit(parsed, None)?,
            SubmitMode::Queued(id) => run_submit(parsed, Some(id))?,
            SubmitMode::Batch(request) => submit::run_submit_batch(parsed, request)?,
            SubmitMode::Preverify => advance::run_preverify(parsed)?,
        },
        "advance" => advance::run_advance(parsed)?,
        "push" => run_push(parsed)?,
        "sync" => run_sync(parsed)?,
        "repair" => run_repair(parsed)?,
        "representation" => run_representation(parsed)?,
        "checkpoint" => run_checkpoint(parsed)?,
        "queue" => run_queue(parsed)?,
        "integration" => run_integration(parsed)?,
        "status" => run_status(parsed)?,
        "events" => run_events(parsed)?,
        "metrics" => run_metrics(parsed)?,
        "train" => run_train(parsed)?,
        "insights" => run_insights(parsed)?,
        "blockers" => run_blockers(parsed)?,
        "unblock" => run_unblock(parsed)?,
        "doctor" => run_doctor(parsed)?,
        "quick-test" => run_quick_test(parsed)?,
        "trust" => run_trust_command(&parsed)?,
        "verify-loop" | "e2e" => run_verify_loop(parsed)?,
        "init" => run_init(parsed)?,
        "certify" | "scaffold" => run_certify_scaffold(parsed, subcommand)?,
        "handoff" => run_handoff(parsed)?,
        "task" => run_task(parsed)?,
        "heartbeat" => run_heartbeat(
            parsed,
            heartbeat.ok_or_else(|| {
                UsageError::Message("session heartbeat requires an acquired operation guard".into())
            })?,
        )?,
        "finish" => run_finish(parsed)?,
        "close" => run_close(parsed)?,
        "gc" => run_gc(parsed)?,
        "worktrees" => run_worktrees(parsed)?,
        "storage" => run_storage(parsed)?,
        "cleanup" => run_cleanup(parsed)?,
        "-h" | "--help" => return Err(UsageError::Help),
        other => {
            return Err(UsageError::Message(format!(
                "unknown broker subcommand {other:?} — see `aethyme broker --help`"
            )));
        }
    }
    Ok(())
}

/// A session command that needs the checkout of an open session whose
/// checkout was parked recreates it first (see `broker::park`); the restored
/// checkout is reported on stderr. A restore that cannot complete refuses
/// the command with the one command that retries it.
fn restore_parked_checkout_for_command(
    subcommand: &str,
    parsed: &Parsed,
    context: Option<&SessionOperationContext>,
) -> Result<(), UsageError> {
    let Some(context) = context else {
        return Ok(());
    };
    if !context.session_open
        || parsed.read_only_snapshot
        || !crate::broker::command_restores_parked_checkout(subcommand)
    {
        return Ok(());
    }
    let parked = {
        let store = crate::BrokerStore::open_snapshot_in_repo(&context.main_root)?;
        crate::broker::parked_checkout_in(&store, context.session_id).is_some()
    };
    if !parked {
        return Ok(());
    }
    let broker = open_broker(false)?;
    if let Some(restored) = broker.restore_parked_checkout(context.session_id)? {
        for line in restored.lines(context.session_id) {
            eprintln!("{line}");
        }
    }
    Ok(())
}

/// Commands that can delete a checkout, a branch or reclaimed storage. They
/// resolve Git with a probe this process runs, never from the per-user probe
/// cache: a cached acceptance cannot see a wrapper whose behaviour changed
/// while its file did not. Deletion primitives re-check on their own
/// (`git::ensure_fresh_git_verdict`), so a command missing here is slower to
/// refuse, never weaker.
///
/// `gc __check-due` is left out: it only decides whether to start a worker,
/// which probes for itself, and it runs after almost every command.
pub(super) fn command_can_discard_work(args: &[String]) -> bool {
    if args.get(1).map(String::as_str) == Some(crate::gc::due_check::DUE_CHECK_ACTION) {
        return false;
    }
    matches!(
        args.first().map(String::as_str),
        Some("finish" | "close" | "cleanup" | "gc" | "reclaim" | "storage" | "worktrees")
    )
}
