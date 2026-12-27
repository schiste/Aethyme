//! The `gc` command.

use super::*;

/// `broker gc`.
pub(in super::super) fn run_gc(parsed: Parsed) -> Result<(), UsageError> {
    let action = parsed
        .positional
        .first()
        .map(String::as_str)
        .ok_or_else(|| {
            UsageError::Message(
                "gc requires `plan`, `apply --confirm <sha256>`, `abandon --confirm <sha256>`, `forget-abandoned --confirm <sha256>`, `artifact-use reconcile plan <session-id>`, `artifact-use reconcile apply <session-id> --confirm <sha256>`, or `sweep`".into(),
            )
        })?;
    if action == "service" {
        return run_gc_sweep_service(parsed);
    }
    if action == "__continue-artifacts" {
        return run_artifact_sweep_continuation_worker(parsed);
    }
    if action == crate::gc::due_check::DUE_CHECK_ACTION {
        let root = parsed
            .positional
            .get(1)
            .ok_or_else(|| UsageError::Message("the due check requires its repository".into()))?;
        crate::gc::due_check::run_due_check_process(std::path::Path::new(root))?;
        return Ok(());
    }
    if action == crate::gc::TRASH_CATCHUP_ACTION {
        return run_trash_catchup_lane_process(parsed);
    }
    if action == crate::gc::RETIRE_LANE_ACTION {
        return run_checkout_retirement_lane_process(parsed);
    }
    // A managed sweep tick is a detached worker: its starved background lanes
    // may queue for the lifecycle lock (see `DetachedBackgroundWorker`).
    #[cfg(target_os = "macos")]
    let _detached_worker = (action == "sweep" && crate::gc_sweep_service::managed_tick_requested())
        .then(crate::file_lock::DetachedBackgroundWorker::enter);
    if action == "artifact-use" {
        return run_gc_artifact_use_reconcile(parsed);
    }
    if action == "remote-branches" {
        return run_gc_remote_branches(parsed);
    }
    if action == "trash" {
        return run_gc_trash(parsed);
    }
    if action == "storage" {
        if parsed.positional.get(1).map(String::as_str) != Some("maintenance-lock") {
            return Err(UsageError::Message(
                "gc storage accepts `maintenance-lock plan` or `maintenance-lock apply --confirm <sha256>`".into(),
            ));
        }
        let mut storage = parsed;
        storage.positional.remove(0);
        return run_storage(storage);
    }
    if parsed.positional.len() != 1 {
        return Err(UsageError::Message(
            "gc accepts one action: `plan`, `apply --confirm <sha256>`, `abandon --confirm <sha256>`, `forget-abandoned --confirm <sha256>`, `artifact-use reconcile <plan|apply> <session-id>`, or `sweep`".into(),
        ));
    }
    if parsed.service_directory.is_some()
        || parsed.request_key.is_some()
        || parsed.deadline_ms.is_some()
    {
        if parsed.exclude_orphans {
            return Err(UsageError::Message(
                "--exclude-orphans is not supported by shared planning".into(),
            ));
        }
        if action != "plan" || parsed.confirm.is_some() {
            return Err(UsageError::Message(
                "shared service options require gc plan without --confirm".into(),
            ));
        }
        let (Some(directory), Some(key), Some(deadline_ms)) = (
            parsed.service_directory.as_deref(),
            parsed.request_key.as_deref(),
            parsed.deadline_ms,
        ) else {
            return Err(UsageError::Message("shared planning requires --service-directory, --request-key and --deadline-ms together".into()));
        };
        return run_shared_gc_plan(&parsed, directory, key, deadline_ms);
    }
    if matches!(action, "abandon" | "forget-abandoned") && parsed.include_active_gate_cache {
        return Err(UsageError::Message(format!(
            "gc {action} does not accept --include-active-gate-cache"
        )));
    }
    if matches!(action, "abandon" | "forget-abandoned") {
        if parsed.read_only_snapshot {
            return Err(UsageError::Message(format!(
                "gc {action} changes the repository journal and does not accept --read-only-snapshot"
            )));
        }
        if parsed.confirm.is_none() {
            let required = if action == "abandon" {
                "pending-digest"
            } else {
                "archived-plan-digest"
            };
            return Err(UsageError::Message(format!(
                "gc {action} requires --confirm <{required}>"
            )));
        }
    }
    #[cfg(target_os = "macos")]
    let mut managed_tick = {
        if action != "sweep" && crate::gc_sweep_service::managed_tick_requested() {
            return Err(UsageError::Message(
                "managed GC service markers are valid only for the fixed `gc sweep --json` tick"
                    .into(),
            ));
        }
        if action == "sweep" {
            let tick = preflight_managed_gc_tick(&parsed)?;
            if tick.is_some() {
                // The launchd tick is the one periodic, broker-owned process
                // on the host: it keeps releases flowing to machines with no
                // agent sessions starting. Detached and rate limited.
                crate::auto_update::maybe_start_background();
            }
            tick
        } else {
            None
        }
    };
    #[cfg(not(target_os = "macos"))]
    {
        let requested = std::env::var_os("AETHYME_GC_SWEEP_SERVICE_UUID").is_some()
            || std::env::var_os("AETHYME_GC_SWEEP_SERVICE_GENERATION").is_some();
        if requested {
            return Err(UsageError::Message(
                "managed GC service ticks are supported only on macOS".into(),
            ));
        }
    }
    // Refuse a malformed action before any writable open below: that open
    // resumes GC maintenance and runs the bounded sweep, which may remove an
    // eligible checkout, and a refused command must change nothing.
    match action {
        "plan" if parsed.confirm.is_some() => {
            return Err(UsageError::Message(
                "gc plan does not accept --confirm; review its emitted digest".into(),
            ));
        }
        "apply" if parsed.confirm.is_none() => {
            return Err(UsageError::Message(
                "gc apply requires --confirm <sha256>".into(),
            ));
        }
        "plan" | "apply" | "abandon" | "forget-abandoned" | "sweep" => {}
        other => {
            return Err(UsageError::Message(format!(
                "unknown gc action {other:?}; expected `plan`, `apply`, `abandon`, `forget-abandoned` or `sweep`"
            )));
        }
    }
    #[cfg(target_os = "macos")]
    let _host_turn = if let Some(tick) = managed_tick.as_ref()
        && let Some(host) = crate::host_state::default_host_state_dir()
    {
        match crate::gc::coordination::heavy(&host) {
            Ok(permit) => permit,
            Err(reason) => {
                let message = format!("scheduled sweep deferred: {reason}");
                crate::gc_sweep_service::record_managed_tick(tick, None, Some(&message))?;
                out!("{}", serde_json::json!({"deferred":true,"reason":reason}));
                return Ok(());
            }
        }
    } else {
        None
    };
    // A normal Broker::open resumes confirmed GC maintenance at startup. The
    // journal-recovery commands must operate on the pending journal before
    // any startup maintenance can consume it, so use its read-only DB snapshot
    // while the command itself takes the repository GC lock for file changes.
    // The open validates the worktree root on the pool volume and can block
    // there (a privacy consent nobody answers from a launchd job): a managed
    // tick holds no installer claim across it, so refresh, install and
    // control stay usable, and takes the claim back before sweeping.
    #[cfg(target_os = "macos")]
    if let Some(tick) = managed_tick.as_mut() {
        tick.release_claim();
    }
    let broker_result = if matches!(action, "abandon" | "forget-abandoned") {
        open_broker(true)
    } else {
        open_broker(parsed.read_only_snapshot)
    };
    // A generation changed meanwhile gets `last-error.json` (generation-free),
    // never a last-pass receipt bound to the plan it no longer is.
    #[cfg(target_os = "macos")]
    if let (Ok(_), Some(tick)) = (&broker_result, managed_tick.as_mut())
        && let Err(error) = tick.reclaim()
    {
        let message = format!("managed GC tick refused after the broker opened: {error}");
        crate::gc_sweep_service::record_tick_failure(&message);
        return Err(UsageError::Message(message));
    }
    let mut broker = match broker_result {
        Ok(broker) => broker,
        Err(error) => {
            // The claim was released for the open: record under it again, or
            // generation-free when the plan changed meanwhile.
            #[cfg(target_os = "macos")]
            if let Some(tick) = managed_tick.as_mut() {
                tick.record_open_failure(&format!("broker open failed: {error:?}"))?;
            }
            return Err(error);
        }
    };
    match action {
        "plan" => {
            let plan = broker.gc_plan_for_cli(
                parsed.include_active_gate_cache,
                parsed.full_scan,
                parsed.exclude_orphans,
            )?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&plan)?);
            } else {
                render_gc_plan(&plan, parsed.detail, parsed.full_scan);
            }
        }
        "apply" => {
            let confirm = parsed.confirm.as_deref().ok_or_else(|| {
                UsageError::Message("gc apply requires --confirm <sha256>".into())
            })?;
            let report = broker.gc_apply_for_cli(
                confirm,
                parsed.include_active_gate_cache,
                parsed.full_scan,
                parsed.exclude_orphans,
            )?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                render_gc_apply(&report);
            }
            if !report.complete {
                return Err(UsageError::Message(report.recovery_action.unwrap_or_else(
                    || {
                        format!(
                            "GC paused; resume with `aethyme broker gc apply --confirm {confirm}`"
                        )
                    },
                )));
            }
        }
        "abandon" => {
            let confirm = parsed.confirm.as_deref().ok_or_else(|| {
                UsageError::Message("gc abandon requires --confirm <pending-digest>".into())
            })?;
            let report = broker.gc_abandon_pending(confirm)?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                out!(
                    "Archived the pending GC journal {} ({} bytes) at {}.",
                    report.digest,
                    report.bytes_archived,
                    report.archive_path
                );
                out!("  no retained rows, files, worktrees or artifacts were removed");
                out!("  next: review a fresh plan with `aethyme broker gc plan`");
            }
        }
        "forget-abandoned" => {
            let confirm = parsed.confirm.as_deref().ok_or_else(|| {
                UsageError::Message(
                    "gc forget-abandoned requires --confirm <archived-plan-digest>".into(),
                )
            })?;
            let report = broker.gc_forget_abandoned(confirm)?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                out!(
                    "Forgot GC archive or staging files for {} ({} bytes). No retained data was removed.",
                    report.digest,
                    report.bytes_forgotten
                );
            }
        }
        "sweep" => {
            let sweep = broker.gc_sweep_artifacts();
            #[cfg(target_os = "macos")]
            if let Err(error) = &sweep
                && let Some(tick) = managed_tick.as_ref()
            {
                crate::gc_sweep_service::record_managed_tick(tick, None, Some(&error.to_string()))
                    .map_err(|receipt_error| {
                        UsageError::Message(format!(
                            "GC sweep failed ({error}); writing its managed tick receipt failed: {receipt_error}"
                        ))
                    })?;
            }
            let report = sweep?;
            #[cfg(target_os = "macos")]
            if let Some(tick) = managed_tick.as_ref() {
                crate::gc_sweep_service::record_managed_tick(tick, Some(&report), None)?;
            }
            // The background worker's remote passes: re-read the parents of
            // open stacked sessions, then the opt-in, bounded deletion of
            // merged session branches. Neither runs from a read-only snapshot.
            let (stack_failures, remote_branches) = if parsed.read_only_snapshot {
                (Vec::new(), None)
            } else {
                (
                    broker.reconcile_open_session_stacks(
                        &crate::session_stack::GhCliPullRequestReader,
                    ),
                    broker.run_remote_branch_cleanup(),
                )
            };
            if parsed.json {
                let mut value = serde_json::to_value(&report)?;
                if let Some(remote_branches) = &remote_branches {
                    value["remote_branch_cleanup"] = serde_json::to_value(remote_branches)?;
                }
                if !stack_failures.is_empty() {
                    value["session_stack_failures"] = serde_json::json!(stack_failures);
                }
                out!("{}", serde_json::to_string_pretty(&value)?);
            } else {
                render_gc_sweep(&report);
                for failure in &stack_failures {
                    out!("Stacked session parent not re-read: {failure}");
                }
                if let Some(remote_branches) = &remote_branches {
                    render_remote_branch_cleanup(remote_branches);
                }
            }
        }
        other => {
            return Err(UsageError::Message(format!(
                "unknown gc action {other:?}; expected `plan`, `apply`, `abandon`, `forget-abandoned` or `sweep`"
            )));
        }
    }
    Ok(())
}
