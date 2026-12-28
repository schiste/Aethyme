//! `broker exec` and `broker commit`.

use super::*;

/// `broker exec`.
pub(in super::super) fn run_exec(parsed: Parsed) -> Result<(), UsageError> {
    if parsed.read_only_snapshot {
        return Err(read_only_refusal(
            &parsed,
            "guarded exec",
            "run `aethyme broker advanced exec-status`",
        ));
    }
    let session = parsed
        .session
        .ok_or(UsageError::Message("exec requires --session <id>".into()))?;
    let requested_timeout = exec_timeout_from_seconds(parsed.timeout_seconds)?;
    let open_started = std::time::Instant::now();
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    let open_ms = open_started.elapsed().as_millis() as u64;
    let result = broker.guarded_exec_for_cli(
        session,
        &parsed.exec_command,
        parsed.non_interactive,
        parsed.json,
        requested_timeout,
    )?;
    let receipt_id = result.receipt_id;
    let report = result.report;
    let mut phases = report.phase_timings_ms.clone();
    phases.insert("broker_open".into(), open_ms);
    super::super::telemetry::set_command_metric_details(
        serde_json::json!({"phase_timings_ms": phases}),
    );
    let changed_paths = changed_paths_remaining(&report);
    let next_actions = exec_ownership_next_actions(&report);
    if parsed.json {
        let mut value = serde_json::to_value(&report)?;
        let object = value
            .as_object_mut()
            .expect("guarded exec report is an object");
        object.insert("command_ran".into(), serde_json::Value::Bool(true));
        object.insert(
            "outcome".into(),
            serde_json::to_value(exec_outcome(&report))?,
        );
        object.insert("next_actions".into(), serde_json::to_value(&next_actions)?);
        object.insert(
            "edits_remain".into(),
            serde_json::Value::Bool(!changed_paths.is_empty()),
        );
        object.insert(
            "changed_paths_remaining".into(),
            serde_json::to_value(&changed_paths)?,
        );
        object.insert(
            "execution_receipt_id".into(),
            serde_json::Value::String(receipt_id.clone()),
        );
        out!("{}", serde_json::to_string_pretty(&value)?);
    } else {
        out!(
            "exec session {}: command {}{}",
            session,
            if report.command_timed_out {
                "timed out"
            } else if report.command_success {
                "passed"
            } else {
                "failed"
            },
            report
                .exit_code
                .map(|code| format!(" ({code})"))
                .unwrap_or_default()
        );
        out!("  command ran: yes");
        out!("  execution receipt: {receipt_id}");
        for lease in &report.warned_leases {
            out!(
                "  path overlap: {}",
                crate::lease_wording::session_path_overlap(
                    lease.session_id,
                    &lease.path,
                    lease.reason.as_deref()
                )
            );
            if let Some(changes) = &lease.other_changes {
                out!("{}", crate::overlap_diff::render(changes, "    "));
            }
        }
        out!(
            "  ownership audit after execution: {}",
            if report.ownership_ok {
                "passed"
            } else {
                "failed; the command already ran and its changes remain"
            }
        );
        out!(
            "  edits remain after command: {}",
            if changed_paths.is_empty() {
                "no"
            } else {
                "yes"
            }
        );
        // JSON carries the whole list; a codemod can change thousands of
        // files, so the human summary stays capped like the lists below.
        if changed_paths.is_empty() {
            out!("  changed paths: none");
        } else {
            out!("  changed paths: {}", capped_join(&changed_paths, 8));
        }
        if !report.newly_dirty_paths.is_empty() {
            out!(
                "  newly dirty: {}",
                capped_join(&report.newly_dirty_paths, 8)
            );
        }
        if !report.modified_preexisting_dirty_paths.is_empty() {
            out!(
                "  changed while already dirty: {}",
                capped_join(&report.modified_preexisting_dirty_paths, 8)
            );
        }
        if !report.outside_lease_paths.is_empty() {
            out!(
                "  outside explicit leases: {}",
                capped_join(&report.outside_lease_paths, 8)
            );
        }
        if !report.foreign_paths.is_empty() {
            out!(
                "  adoption-time foreign paths: {}",
                capped_join(&report.foreign_paths, 8)
            );
        }
    }
    if !parsed.json {
        for action in next_actions.iter().take(8) {
            out!("  next: {action}");
        }
        if next_actions.len() > 8 {
            out!(
                "  next: {} additional actions are available with --json",
                next_actions.len() - 8
            );
        }
    }
    if !report.ok {
        // `ok` is `command_success && audit.ok`, so the two causes are
        // already separable. Reporting both as an ownership failure
        // sends the reader to debug leases when the wrapped command
        // simply exited non-zero for its own reasons.
        let guard_refused = !report.ownership_ok;
        if !report.command_timed_out && !report.command_success && !guard_refused {
            // The command ran, the guard found nothing wrong, and the command
            // exited non-zero on its own: that is the command's result, not
            // an Aethyme error. Say so in one neutral line and exit with the
            // command's own code (1 when a signal ended it).
            super::super::telemetry::mark_wrapped_command_failure(report.exit_code.is_none());
            match report.exit_code {
                Some(code) => eprintln!("exec: command exited {code}"),
                None => eprintln!("exec: command ended by a signal"),
            }
            return Err(UsageError::SilentExit(wrapped_command_exit_code(
                report.exit_code,
            )));
        }
        return Err(UsageError::Message(if report.command_timed_out {
            "guarded exec: the command timed out after verified process-group cleanup; \
                 the ownership audit still ran, and any edits remain listed above"
                .to_string()
        } else {
            match (report.command_success, guard_refused) {
                (true, _) => {
                    "guarded exec ownership audit failed after execution: the command already ran \
                          and its changes remain; follow the next actions above"
                        .to_string()
                }
                (false, false) => unreachable!("a command's own failure returns above"),
                (false, true) => format!(
                    "guarded exec: the command ran and exited {}, and it left changed paths outside \
                 this session's ownership (listed above)",
                    report
                        .exit_code
                        .map(|code| code.to_string())
                        .unwrap_or_else(|| "by signal".into())
                ),
            }
        }));
    }
    Ok(())
}

/// Run one normal local Git commit with session ownership checks before and
/// after the command. Git's configured commit hooks remain enabled.
pub(in super::super) fn run_commit(parsed: Parsed) -> Result<(), UsageError> {
    if parsed.read_only_snapshot {
        return Err(read_only_refusal(
            &parsed,
            "broker commit",
            "run it from the live session worktree",
        ));
    }
    let session = parsed
        .session
        .ok_or(UsageError::Message("commit requires --session <id>".into()))?;
    if parsed.exec_command.is_empty() {
        return Err(UsageError::Message(
            "commit requires Git commit arguments after --".into(),
        ));
    }
    crate::broker::validate_session_commit_args(&parsed.exec_command)
        .map_err(UsageError::Message)?;
    if let Some(reason) = crate::git::session_commit_git_environment_refusal() {
        return Err(UsageError::Message(reason.into()));
    }
    let requested_timeout = exec_timeout_from_seconds(parsed.timeout_seconds)?;
    let caller_cwd = std::env::current_dir()
        .map_err(|error| UsageError::Message(format!("cannot resolve cwd: {error}")))?;
    let mut broker = open_broker(false)?;
    let report = broker.guarded_commit_for_cli(
        session,
        &caller_cwd,
        &parsed.exec_command,
        parsed.non_interactive,
        parsed.json,
        requested_timeout,
    )?;
    if parsed.json {
        let mut value = serde_json::to_value(&report)?;
        let object = value
            .as_object_mut()
            .expect("guarded commit report is an object");
        object.insert(
            "outcome".into(),
            serde_json::Value::String(
                if report.post_commit_audit_complete {
                    if report.ok {
                        "passed"
                    } else if !report.execution.command_success {
                        "command_failed"
                    } else {
                        "ownership_failed"
                    }
                } else {
                    "post_commit_audit_unknown"
                }
                .into(),
            ),
        );
        out!("{}", serde_json::to_string_pretty(&value)?);
    } else {
        out!(
            "commit session {}: command {}{}",
            session,
            if report.execution.command_timed_out {
                "timed out"
            } else if report.execution.command_success {
                "passed"
            } else {
                "failed"
            },
            report
                .execution
                .exit_code
                .map(|code| format!(" ({code})"))
                .unwrap_or_default()
        );
        out!(
            "  command ran: {}",
            match report.command_ran {
                Some(true) => "yes",
                Some(false) => "no",
                None => "unknown",
            }
        );
        out!("  execution receipt: {}", report.execution_receipt_id);
        out!(
            "  committed-path ownership audit: {}",
            if !report.post_commit_audit_complete {
                "unknown; inspect the worktree before retrying"
            } else if report
                .committed_ownership
                .as_ref()
                .is_some_and(|audit| audit.ok)
            {
                "passed"
            } else {
                "failed; the command already ran and its changes remain"
            }
        );
        if let Some(paths) = &report.committed_paths {
            out!(
                "  committed paths: {}",
                if paths.is_empty() {
                    "none".to_owned()
                } else {
                    capped_join(paths, 8)
                }
            );
        }
        if let Some(error) = &report.post_commit_audit_error {
            out!("  post-commit audit detail: {error}");
        }
    }
    if !report.ok {
        if report.commit_command_failed_alone() {
            super::super::telemetry::mark_wrapped_command_failure(
                report.execution.exit_code.is_none(),
            );
        }
        return Err(UsageError::Message(if !report.post_commit_audit_complete {
            format!(
                "broker commit ran, but its complete post-commit ownership audit is unknown; inspect the worktree and execution receipt {} before retrying",
                report.execution_receipt_id
            )
        } else if !report.execution.command_success {
            format!(
                "broker commit ran and exited {}; inspect the worktree and execution receipt {} before retrying",
                report
                    .execution
                    .exit_code
                    .map(|code| code.to_string())
                    .unwrap_or_else(|| "by signal".into()),
                report.execution_receipt_id
            )
        } else {
            format!(
                "broker commit ran, but ownership verification failed; inspect the worktree and execution receipt {} before retrying",
                report.execution_receipt_id
            )
        }));
    }
    Ok(())
}

pub(super) fn exec_timeout_from_seconds(
    seconds: Option<u64>,
) -> Result<Option<std::time::Duration>, UsageError> {
    match seconds {
        None => Ok(None),
        Some(seconds @ 1..=86_400) => Ok(Some(std::time::Duration::from_secs(seconds))),
        Some(_) => Err(UsageError::Message(
            "--timeout for broker exec must be between 1 and 86400 seconds".into(),
        )),
    }
}
