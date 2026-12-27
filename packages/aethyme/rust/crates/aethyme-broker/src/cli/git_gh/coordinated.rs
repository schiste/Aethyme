//! `broker git` and `broker gh`.

use super::*;

/// The `broker advanced git|gh` invocation as typed, kept to print the
/// corrected command when the broker refuses it for a missing flag.
struct OperationEcho {
    pub(super) subcommand: String,
    pub(super) session: i64,
    pub(super) repository: Option<String>,
    pub(super) effect: Option<String>,
    pub(super) scope: Option<String>,
    pub(super) destructive: bool,
    pub(super) cross_session: Option<i64>,
    pub(super) ref_write_acknowledged: bool,
    pub(super) reason: Option<String>,
    pub(super) no_wait: bool,
    pub(super) queue_timeout_seconds: Option<u64>,
    pub(super) json: bool,
    pub(super) args: Vec<String>,
}

impl OperationEcho {
    /// The same command with the missing flags added before `--`. A
    /// repository that cannot be inferred stays a visible placeholder.
    fn corrected(&self, missing: &crate::MissingOperationFlags) -> String {
        let quote = crate::broker::shell_quote;
        let mut words = vec![
            "aethyme".to_string(),
            "broker".into(),
            "advanced".into(),
            self.subcommand.clone(),
            "--session".into(),
            self.session.to_string(),
        ];
        let repository = match (&self.repository, &missing.repository) {
            (Some(repository), _) => Some(quote(repository)),
            (None, Some(Some(inferred))) => Some(quote(inferred)),
            (None, Some(None)) => Some("<owner/name>".to_string()),
            (None, None) => None,
        };
        if let Some(repository) = repository {
            words.extend(["--repo".to_string(), repository]);
        }
        if let Some(effect) = &self.effect {
            words.extend(["--effect".to_string(), quote(effect)]);
        }
        if let Some(scope) = &self.scope {
            words.extend(["--scope".to_string(), quote(scope)]);
        }
        if self.destructive || missing.destructive {
            words.push("--destructive".into());
        }
        if let Some(session) = self.cross_session {
            words.extend(["--cross-session".to_string(), session.to_string()]);
        }
        if self.ref_write_acknowledged {
            words.push("--ref-write-acknowledged".into());
        }
        match &self.reason {
            Some(reason) => words.extend(["--reason".to_string(), quote(reason)]),
            None if missing.reason_required => {
                words.extend(["--reason".to_string(), "'<authorization>'".to_string()]);
            }
            None => {}
        }
        if self.no_wait {
            words.push("--no-wait".into());
        }
        if let Some(seconds) = self.queue_timeout_seconds {
            words.extend(["--queue-timeout".to_string(), seconds.to_string()]);
        }
        if self.json {
            words.push("--json".into());
        }
        words.push("--".into());
        words.extend(self.args.iter().map(|arg| quote(arg)));
        words.join(" ")
    }
}

/// `broker git` | `broker gh`.
pub(in super::super) fn run_git_gh(parsed: Parsed, subcommand: &str) -> Result<(), UsageError> {
    let session = parsed.session.ok_or(UsageError::Message(format!(
        "{subcommand} requires --session <id>"
    )))?;
    let provider = if subcommand == "git" {
        crate::OperationProvider::Git
    } else {
        crate::OperationProvider::Github
    };
    let declared_effect = parse_operation_effect(parsed.effect.as_deref())?;
    let echo = OperationEcho {
        subcommand: subcommand.to_string(),
        session,
        repository: parsed.repository.clone(),
        effect: parsed.effect.clone(),
        scope: parsed.scope.clone(),
        destructive: parsed.destructive,
        cross_session: parsed.cross_session,
        ref_write_acknowledged: parsed.ref_write_acknowledged,
        reason: parsed.reason.clone(),
        no_wait: parsed.no_wait,
        queue_timeout_seconds: parsed.queue_timeout_seconds,
        json: parsed.json,
        args: parsed.exec_command.clone(),
    };
    let request = crate::CoordinatedCommand {
        session_id: session,
        provider,
        repository: parsed.repository,
        resolved_target: None,
        scope: parsed.scope,
        declared_effect,
        destructive_confirmed: parsed.destructive,
        cross_session: parsed.cross_session,
        ref_write_acknowledged: parsed.ref_write_acknowledged,
        authorization_reason: parsed.reason,
        args: parsed.exec_command,
    };
    let queue_wait = match (parsed.no_wait, parsed.queue_timeout_seconds) {
        (true, Some(_)) => {
            return Err(UsageError::Message(
                "--no-wait and --queue-timeout are mutually exclusive".into(),
            ));
        }
        (true, None) => crate::QueueWait::Refuse,
        (false, Some(seconds)) => crate::QueueWait::Seconds(seconds),
        (false, None) => crate::QueueWait::Forever,
    };
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    // `HEAD` is per-worktree state, and the coordinated command runs
    // inside the *session* worktree rather than wherever the operator
    // stood. Resolving it there publishes that session's commit under
    // the branch name typed here, and the push reports success (#269).
    // The check lives at this layer because "the caller's directory" is
    // a property of this invocation, not of the broker: an in-process
    // caller has no meaningful cwd, and asking the process for one
    // would make library behaviour depend on ambient state.
    if request.provider == crate::OperationProvider::Git {
        let symbolic = crate::worktree_relative_push_sources(&request.args);
        if !symbolic.is_empty()
            && let Ok(record) = broker.store().session(request.session_id)
            && let Ok(caller) = std::env::current_dir()
            && !crate::is_within(&caller, std::path::Path::new(&record.worktree_path))
        {
            return Err(UsageError::Message(format!(
                "refusing a worktree-relative push source from outside the session \
                 worktree: {}\n  caller cwd:         {}\n  session {} worktree: {}\n\
                 `HEAD` resolves in the session worktree, not where you are. Push an \
                 explicit commit (`git rev-parse HEAD`) or run from the session worktree.",
                symbolic.join(", "),
                caller.display(),
                record.id,
                record.worktree_path,
            )));
        }
    }
    let session_worktree = broker
        .store()
        .session(session)
        .ok()
        .map(|record| record.worktree_path);
    let report = match broker.run_coordinated_operation_with_wait(request, queue_wait) {
        Ok(report) => report,
        Err(crate::BrokerOpError::InvalidCoordinatedOperation { reason }) => {
            // A refusal for a missing flag is only useful with the command
            // that would pass, so print it whole instead of making the reader
            // rebuild a long argv by hand.
            let repo = crate::GitRepo::discover(broker.main_root()).ok();
            let missing = repo.as_ref().and_then(|repo| {
                crate::missing_operation_flags(
                    &reason,
                    provider,
                    &echo.args,
                    declared_effect,
                    echo.repository.is_some(),
                    repo,
                )
            });
            let reason = match missing {
                Some(missing) => format!("{reason}\n  run instead: {}", echo.corrected(&missing)),
                None => reason,
            };
            let reason = crate::session_push::with_pre_push_path_hint(&reason);
            return Err(crate::BrokerOpError::InvalidCoordinatedOperation { reason }.into());
        }
        Err(error) => return Err(error.into()),
    };
    render_coordinated_operation(&report, session_worktree.as_deref(), parsed.json)?;
    // The child's result above is true; only its database record is late.
    // Say so on stderr so a `--json` report stays machine-readable (it
    // carries the same fact as `outcome_record_pending`).
    if let Some(pending) = &report.outcome_record_pending {
        eprintln!("warning: {}", pending.message(report.operation.status));
    }
    // The database disagrees with what this run's child did: the observed
    // result above stands, and the disagreement is kept for review.
    if let Some(conflict) = &report.outcome_conflict {
        eprintln!("warning: {}", conflict.message());
    }
    // After the coordinated operation returned, so the repository
    // write lock is released. Starting the watch inside it would hold
    // that lock across a provider call (#138). Opt-in only: a fleet
    // that watched every PR it opens would deliver interruptions to
    // agents that never asked for them.
    if let Some(number) = report.created_pull_request {
        let session = report.operation.session_id;
        let repository = report
            .github_target
            .as_ref()
            .map(|target| target.display_slug.clone())
            .unwrap_or_else(|| report.operation.repository.clone());
        let root = broker.main_root().to_path_buf();
        if crate::pr_monitoring_is_active(&root, session) {
            // Comments and reviews, not checks: this exists to route
            // human review back to the agent, and check churn on a
            // busy PR would bury it. An empty list is rejected as
            // meaning nothing, so the default must be explicit.
            match broker.start_pull_request_watch(
                session,
                &repository,
                number,
                vec![
                    crate::PullRequestActivityKind::Comment,
                    crate::PullRequestActivityKind::Review,
                ],
                300,
                &crate::GithubCliPullRequestWatchProvider,
                now_ms(),
            ) {
                Ok(watch) => out!(
                    "Watching pull request {number} for session {session} (watch {})",
                    watch.id
                ),
                // Monitoring is an addition to the work, never a reason
                // to report the pull request itself as failed.
                Err(error) => {
                    out!("Pull request {number} opened; watch not started: {error}")
                }
            }
        } else {
            out!(
                "Pull request {number} opened. PR monitoring is off for session {session}; enable with:"
            );
            out!("  aethyme broker advanced watch pr monitoring activate --session {session}");
        }
    }
    if !report.ok() {
        if let Some(recovery) = report.unknown_outcome_recovery() {
            return Err(UsageError::Exit {
                message: recovery.to_string(),
                code: crate::exit_status::OUTCOME_UNKNOWN,
            });
        }
        return Err(UsageError::Message(coordinated_failure_message(
            subcommand, &report,
        )));
    }
    Ok(())
}

/// Lines of provider stderr carried into a coordinated failure's message.
const COORDINATED_FAILURE_STDERR_LINES: usize = 3;

/// The failure line for a coordinated operation, with the end of the
/// provider's stderr: that is where git and gh say why (`index.lock exists`,
/// `HTTP 422`), and without it the recorded failure names only an id.
fn coordinated_failure_message(
    subcommand: &str,
    report: &crate::CoordinatedOperationReport,
) -> String {
    let mut message = format!(
        "coordinated {subcommand} operation {} failed",
        report.operation.id
    );
    if let Some(code) = report.operation.exit_code {
        message.push_str(&format!(" (exit {code})"));
    }
    if !report.stdout_truncated && !report.stderr_truncated {
        let lines: Vec<&str> = report
            .stderr
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect();
        let tail = &lines[lines.len().saturating_sub(COORDINATED_FAILURE_STDERR_LINES)..];
        if !tail.is_empty() {
            message.push_str(": ");
            message.push_str(&tail.join(" | "));
        }
    }
    if report.stdout_truncated {
        message.push_str(
            "\nprovider stdout exceeded the broker capture limit; captured output is incomplete",
        );
    }
    if report.stderr_truncated {
        message.push_str(
            "\nprovider stderr exceeded the broker capture limit; captured output is incomplete",
        );
    }
    if !report.stdout_truncated
        && !report.stderr_truncated
        && let Some(hint) =
            crate::session_push::missing_executable_path_hint(&report.stdout, &report.stderr)
    {
        message.push('\n');
        message.push_str(hint);
    }
    message
}
