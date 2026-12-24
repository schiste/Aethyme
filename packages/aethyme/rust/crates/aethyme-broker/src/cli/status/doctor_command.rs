//! `broker doctor`.

use super::*;

/// `broker doctor`.
pub(in super::super) fn run_doctor(parsed: Parsed) -> Result<(), UsageError> {
    match parsed.positional.first().map(String::as_str) {
        None => {}
        Some("plan") if parsed.positional.len() == 1 => return run_doctor_plan(&parsed),
        Some("apply") if parsed.positional.len() == 1 => return run_doctor_apply(&parsed),
        Some(other) => {
            return Err(UsageError::Message(format!(
                "unknown doctor action {other:?}; expected `doctor`, `doctor plan` or `doctor apply --confirm <sha256>`"
            )));
        }
    }
    let command_started = std::time::Instant::now();
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    let mut report = if parsed.fix_version {
        broker.doctor_with_version_fix()?
    } else {
        broker.doctor()?
    };
    // Blocker enrichment used to run after `doctor()` dropped its Git
    // deadline, so the command could exceed its interactive budget while
    // resolving the repository identity. It is supplemental: if any doctor
    // check was cut, or the command envelope is spent, report it as unknown.
    let blocker_deadline = command_started + std::time::Duration::from_secs(9);
    let blocker_report =
        if report.deferred_checks.is_empty() && std::time::Instant::now() < blocker_deadline {
            let _git_deadline = crate::git::limit_git_until(blocker_deadline);
            let blockers = broker.blockers();
            if std::time::Instant::now() < blocker_deadline {
                blockers
            } else {
                report.deferred_checks.push("blockers".into());
                report.budget_cut.push("blockers".into());
                doctor_blockers_deferred()
            }
        } else {
            report.deferred_checks.push("blockers".into());
            report.budget_cut.push("blockers".into());
            doctor_blockers_deferred()
        };
    report.deferred_checks.sort();
    report.deferred_checks.dedup();
    report.budget_cut.sort();
    report.budget_cut.dedup();
    if parsed.json {
        let mut value = serde_json::to_value(&report)?;
        value["blockers"] = serde_json::to_value(&blocker_report.blockers)?;
        if !blocker_report.unavailable.is_empty() {
            value["blocker_sources_unavailable"] =
                serde_json::to_value(&blocker_report.unavailable)?;
        }
        out!("{}", serde_json::to_string_pretty(&value)?);
    } else {
        out!("integrity: {}", report.integrity);
        out!(
            "version: {} — {}",
            report.version.status.as_str(),
            report.version.message
        );
        if let Some(revision) = report.version.binary.revision.as_ref().or(report
            .version
            .binary
            .describe
            .as_ref())
        {
            out!(
                "  binary: aethyme {} ({revision})",
                report.version.binary.version
            );
        } else {
            out!("  binary: aethyme {}", report.version.binary.version);
        }
        if let Some(path) = &report.version.binary.path {
            out!("  path: {path}");
        }
        if report.version.repo_is_aethyme_source {
            let integration = report
                .version
                .integration_describe
                .as_deref()
                .or(report.version.integration_head.as_deref())
                .unwrap_or("unknown");
            out!(
                "  integration: {} {integration}",
                report.version.integration_branch
            );
        }
        if let Some(movement) = &report.integration_movement {
            out!("integration movement: {}", movement.message);
            out!(
                "  head: {} @ {}",
                movement.branch,
                short_commit(&movement.head)
            );
            for session in movement.live_sessions.iter().take(5) {
                out!(
                    "  live session {} {} {}",
                    session.id,
                    session.status.as_str(),
                    session.branch
                );
            }
            if movement.live_sessions.len() > 5 {
                out!(
                    "  and {} more live {}",
                    movement.live_sessions.len() - 5,
                    plural(movement.live_sessions.len() - 5, "session", "sessions")
                );
            }
            for command in &movement.commands {
                out!("  run: {command}");
            }
        }
        render_unpushed_work(&report.unpushed_work);
        if !report.budget_cut.is_empty() {
            out!(
                "inspection budget: {} cut short; what it did not reach is unknown, not healthy",
                report.budget_cut.join(", ")
            );
        }
        render_recent_command_failures(&report.recent_command_failures);
        if let Some(finding) = &report.hooks_path {
            out!("git hooks: {}", finding.message());
            out!("  resolved: {}", finding.resolved);
            out!("  fix: {}", finding.fix);
        }
        for metric in &report.environment_budgets_over {
            out!(
                "environment budget over: {} p50 {:.1} > budget {} {}",
                metric.metric,
                metric.p50.unwrap_or_default(),
                metric.budget.unwrap_or_default(),
                if metric.unit == "seconds" { "s" } else { "MiB" },
            );
            out!("  run: aethyme env budgets");
        }
        for recovery in &report.preparation_rotation_recovery {
            out!(
                "preparation-cache rotation recovery {}",
                crate::preparation::recovery_state::describe(recovery)
            );
            if recovery.state != crate::RotationRecoveryState::Complete {
                out!(
                    "  progress is kept between attempts; run: aethyme broker submit prepare --session <id>"
                );
            }
        }
        if let Some(latest) = report.automation_issue_refusals.last() {
            out!(
                "automation issues refused: {} kept, latest {} for {} ({})",
                report.automation_issue_refusals.len(),
                latest.code,
                latest.fingerprint,
                latest.repository
            );
            if report
                .automation_issue_refusals
                .iter()
                .any(|refusal| refusal.code == "automation_issues_denied")
            {
                out!(
                    "  outcomes stay local while [automation] issues is not \"allow\" on the default branch"
                );
            }
        }
        if let Some(leftover) = &report.leftover_integration_work {
            out!(
                "integration leftover work: {} [{}]",
                leftover.summary,
                leftover.severity.as_str()
            );
            for evidence in &leftover.evidence {
                out!("  {evidence}");
            }
            for command in &leftover.commands {
                out!("  run: {command}");
            }
        }
        if let Some(repair) = &report.version_repair {
            out!(
                "version repair: {} — {}",
                repair.status.as_str(),
                repair.message
            );
            if repair.attempted {
                out!("  duration: {}ms", repair.duration_ms);
                if let Some(code) = repair.exit_code {
                    out!("  exit: {code}");
                }
                for step in &repair.steps {
                    out!(
                        "  {} {}: {}",
                        step.component,
                        step.action,
                        if step.success { "pass" } else { "fail" }
                    );
                    out!("    command: {}", step.command.join(" "));
                    if let Some(code) = step.exit_code {
                        out!("    exit: {code}");
                    }
                }
                if repair.steps.is_empty() {
                    out!("  command: {}", repair.command.join(" "));
                }
            }
            if !repair.stdout_tail.is_empty() {
                out!("  stdout tail:");
                for line in &repair.stdout_tail {
                    out!("    {line}");
                }
            }
            if !repair.stderr_tail.is_empty() {
                out!("  stderr tail:");
                for line in &repair.stderr_tail {
                    out!("    {line}");
                }
            }
        }
        if report.missing_worktrees.is_empty() {
            out!("worktrees: all live session worktrees exist");
        } else {
            for id in &report.missing_worktrees {
                out!("worktrees: session {id} worktree is missing (adopt gone stale?)");
            }
        }
        if report.orphaned_pidfiles.is_empty() {
            out!("gate runs: no orphaned pidfiles");
        } else {
            for name in &report.orphaned_pidfiles {
                out!("gate runs: orphaned pidfile removed: {name}");
            }
        }
        if blocker_report.blockers.is_empty() && blocker_report.unavailable.is_empty() {
            out!("blockers: none");
        } else {
            render_blockers(&blocker_report);
        }
        out!(
            "retention: {} rows, {} files, {} worktrees, {} retained, {} reclaimable; {} protected findings",
            report.retention.candidate_rows,
            report.retention.candidate_files,
            report.retention.candidate_worktrees,
            human_bytes(report.retention.estimated_retained_bytes),
            human_bytes(report.retention.estimated_reclaimable_bytes),
            report.retention.blockers,
        );
        for warning in &report.retention.retention_config_warnings {
            out!("  retention warning: {warning}");
        }
        let closed = &report.retention.closed_worktrees;
        if let Some(command) = closed.command.as_deref() {
            out!(
                "  retention: {} closed {} still on disk ({}{}){}; see which GC would reclaim with `{command}`",
                closed.count,
                crate::broker::plural_word(
                    closed.count,
                    "session's checkout",
                    "sessions' checkouts"
                ),
                if closed.unmeasured_count > 0 {
                    "at least "
                } else {
                    ""
                },
                human_bytes(closed.estimated_bytes),
                if closed.adopted_count > 0 {
                    format!(
                        ", plus {} adopted that GC never removes",
                        closed.adopted_count
                    )
                } else {
                    String::new()
                },
            );
        }
        if closed.eligibility_not_inspected_count > 0 {
            out!(
                "  retention: {} retained {} not inspected for cleanup eligibility within the {} s health-check budget; see all of them with `aethyme broker gc plan`",
                closed.eligibility_not_inspected_count,
                crate::broker::plural_word(
                    closed.eligibility_not_inspected_count,
                    "worktree was",
                    "worktrees were",
                ),
                crate::HEALTH_CHECK_ELIGIBILITY_BUDGET.as_secs(),
            );
        }
        // Doctor takes the recorded-size path, so its byte figures
        // can be floors. Say so before the budget line: a floor
        // under the budget is not a pass, it is an unanswered
        // question, and reporting only the pass is how the budget
        // stopped meaning anything (#176).
        if report.retention.unmeasured_directory_count > 0 {
            out!(
                "  retention: {} retained {} never been sized; byte totals above are a floor -- measure with `aethyme broker gc plan`",
                report.retention.unmeasured_directory_count,
                crate::broker::plural_word(
                    report.retention.unmeasured_directory_count,
                    "directory has",
                    "directories have",
                ),
            );
        }
        match report.retention.budget_verdict {
            crate::BudgetVerdict::Over => out!(
                "  warning: retained storage exceeds the configured {} budget; review `aethyme broker gc plan`",
                human_bytes(report.retention.policy.retained_bytes_budget)
            ),
            crate::BudgetVerdict::Unknown => out!(
                "  warning: cannot tell whether retained storage is within the configured {} budget; run `aethyme broker gc plan`",
                human_bytes(report.retention.policy.retained_bytes_budget)
            ),
            crate::BudgetVerdict::Within | crate::BudgetVerdict::Unset => {}
        }
        if let Some(digest) = &report.retention.pending_recovery_digest {
            out!("  recovery pending: aethyme broker gc apply --confirm {digest}");
        }
        if report.retention.artifact_worktrees_not_scanned > 0 {
            out!(
                "  retention: {} retained {} not searched for build output within the {} s health-check budget; see all of them with `aethyme broker gc plan`",
                report.retention.artifact_worktrees_not_scanned,
                crate::broker::plural_word(
                    report.retention.artifact_worktrees_not_scanned,
                    "worktree was",
                    "worktrees were",
                ),
                crate::gc::HEALTH_CHECK_ARTIFACT_SCAN_BUDGET.as_secs(),
            );
        }
        out!("debris across stores and the container runtime: `aethyme broker status doctor plan`");
        if report.healthy() {
            out!("doctor: healthy");
        } else {
            return Err(UsageError::Message("doctor found problems".into()));
        }
    }
    Ok(())
}

fn doctor_blockers_deferred() -> crate::BlockerReport {
    crate::BlockerReport {
        unavailable: vec![crate::BlockerSourceError {
            source: "broker blockers",
            error: "inspection budget expired before blocker sources were checked".into(),
        }],
        ..crate::BlockerReport::default()
    }
}
