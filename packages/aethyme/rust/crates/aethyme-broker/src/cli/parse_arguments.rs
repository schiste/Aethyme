//! Parsing the command line.

use super::*;

pub(super) fn parse(args: &[String]) -> Result<Parsed, UsageError> {
    let mut parsed = Parsed {
        read_only_snapshot: false,
        routine_status_snapshot: false,
        read_only_compatibility: None,
        summary: false,
        compact: false,
        session_view: false,
        full: false,
        status_revision: None,
        refresh: false,
        positional: Vec::new(),
        task: None,
        cmd: None,
        target: None,
        repository: None,
        pull_request: None,
        scope: None,
        effect: None,
        outcome: None,
        inspect_remote: false,
        reason: None,
        agent: None,
        repo_name: None,
        tab_name: None,
        short_name: None,
        ai_provider: None,
        pr_number: None,
        open_pr: false,
        preverify: false,
        push_plan: false,
        session: None,
        to_session: None,
        note_from: None,
        automation_note_id: None,
        cross_session: None,
        ref_write_acknowledged: false,
        note_id: None,
        exec_receipt: None,
        message: None,
        entry: None,
        confirm: None,
        broker_bin: None,
        operation: None,
        before: None,
        limit: None,
        max_minutes: None,
        detail: false,
        active: false,
        status: None,
        provider: None,
        adapter: None,
        worker: None,
        policy: None,
        error_code: None,
        watch_id: None,
        repo_watch_id: None,
        include_drafts: false,
        include_existing: false,
        exclude_authors: None,
        auto_watch: false,
        generation: None,
        events: None,
        ttl_seconds: None,
        timeout_seconds: None,
        wait: None,
        since: None,
        kind: None,
        keep_days: None,
        days: None,
        window: None,
        scorecard: None,
        output_format: None,
        session_limit: None,
        pull_request_limit: None,
        seconds: None,
        upstream: None,
        base: None,
        head: None,
        lane: None,
        resolution_file: None,
        tabs_file: None,
        review_type: None,
        review_state: None,
        note: None,
        verdict: None,
        completed_for_commit: None,
        reviewer_provider: None,
        reviewer_model: None,
        from_provider: false,
        worktree_policy: false,
        report_existing: false,
        write_resolution_template: None,
        worktree: None,
        title: None,
        fingerprint: None,
        body_file: None,
        labels: Vec::new(),
        resolve: false,
        outcome_source: None,
        outcome_failed: false,
        outcome_recovered: false,
        outcome_key: None,
        commits: None,
        output: None,
        grant_out: None,
        cleanup_command: None,
        form: None,
        follow: false,
        json: false,
        force: false,
        check: false,
        dispatch: false,
        reuse: false,
        new_session: false,
        adopt: false,
        replace_stale: false,
        take_over: false,
        stack_on: None,
        unstack: false,
        all: false,
        all_cleaned: false,
        closed_before_ms: None,
        cleanup_after_session: None,
        cleanup_batch: false,
        allow_adopted: false,
        archive_ignored_directories: false,
        retire: false,
        archive: false,
        abandon: false,
        duplicate_of: None,
        keep_worktree: false,
        chau7: false,
        fix_version: false,
        with_gate: false,
        apply: false,
        reclaim_mcp: false,
        idle_hours: None,
        fetch: false,
        dry_run: false,
        detach: false,
        include_active_gate_cache: false,
        exclude_orphans: false,
        full_scan: false,
        service_directory: None,
        request_key: None,
        deadline_ms: None,
        measure: false,
        timings: false,
        destructive: false,
        no_wait: false,
        allow_parallel: false,
        queue_timeout_seconds: None,

        sync_integration: false,
        allow_main_checkout: false,
        no_cache: false,
        probe: false,
        only: None,
        stdout: false,
        include_task: false,
        offline: false,
        required_mode: None,
        planned_paths: Vec::new(),
        declared_scopes: Vec::new(),
        exec_command: Vec::new(),
        non_interactive: false,
        merge_chain: MergeChainFlags::default(),
        given_flags: Vec::new(),
    };
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg.starts_with('-') {
            parsed.given_flags.push(arg.clone());
        }
        match arg.as_str() {
            "--" => {
                parsed.exec_command = iter.cloned().collect();
                break;
            }
            "--json" | "--json-output" => parsed.json = true,
            "--non-interactive" => parsed.non_interactive = true,
            "--summary" => parsed.summary = true,
            "--compact" => parsed.compact = true,
            "--session-view" => parsed.session_view = true,
            "--full" => parsed.full = true,
            "--plan" => parsed.push_plan = true,
            "--since-revision" => {
                parsed.status_revision = Some(
                    iter.next()
                        .ok_or(UsageError::Message(
                            "--since-revision requires a value".into(),
                        ))?
                        .clone(),
                );
            }
            "--refresh" => parsed.refresh = true,
            "--follow" => parsed.follow = true,
            "--since" => {
                let value = iter
                    .next()
                    .ok_or(UsageError::Message("--since requires a value".into()))?;
                parsed.since = Some(value.parse().map_err(|_| {
                    UsageError::Message("--since must be an integer event id".into())
                })?);
            }
            "--before" => {
                let value = iter
                    .next()
                    .ok_or(UsageError::Message("--before requires a value".into()))?;
                parsed.before = Some(value.parse().map_err(|_| {
                    UsageError::Message("--before must be an integer operation id".into())
                })?);
            }
            "--max-minutes" => {
                let value = iter
                    .next()
                    .ok_or(UsageError::Message("--max-minutes requires a value".into()))?;
                parsed.max_minutes = Some(value.parse().map_err(|_| {
                    UsageError::Message("--max-minutes must be a positive integer".into())
                })?);
            }
            "--limit" => {
                let value = iter
                    .next()
                    .ok_or(UsageError::Message("--limit requires a value".into()))?;
                parsed.limit = Some(value.parse().map_err(|_| {
                    UsageError::Message("--limit must be a positive integer".into())
                })?);
            }
            "--detail" => parsed.detail = true,
            "--active" => parsed.active = true,
            "--force" => parsed.force = true,
            "--check" => parsed.check = true,
            "--dispatch" => parsed.dispatch = true,
            "--reuse" => parsed.reuse = true,
            "--new" => parsed.new_session = true,
            "--adopt" => parsed.adopt = true,
            "--all" => parsed.all = true,
            "--all-cleaned" => parsed.all_cleaned = true,
            "--closed-before-ms" => {
                let value = iter.next().ok_or(UsageError::Message(
                    "--closed-before-ms requires a value".into(),
                ))?;
                parsed.closed_before_ms = Some(value.parse().map_err(|_| {
                    UsageError::Message(
                        "--closed-before-ms must be a UTC timestamp in milliseconds".into(),
                    )
                })?);
            }
            "--after-session" => {
                let value = iter.next().ok_or(UsageError::Message(
                    "--after-session requires a value".into(),
                ))?;
                parsed.cleanup_after_session = Some(value.parse().map_err(|_| {
                    UsageError::Message("--after-session must be a non-negative session id".into())
                })?);
            }
            "--archive" => parsed.archive = true,
            "--batch" => parsed.cleanup_batch = true,
            "--allow-adopted" => parsed.allow_adopted = true,
            "--archive-ignored-directories" => parsed.archive_ignored_directories = true,
            "--retire" => parsed.retire = true,
            "--abandon" => parsed.abandon = true,
            "--duplicate-of" => {
                parsed.duplicate_of = Some(
                    iter.next()
                        .and_then(|raw| raw.parse::<i64>().ok().filter(|id| *id > 0))
                        .ok_or(UsageError::Message(
                            "--duplicate-of requires a positive session id".into(),
                        ))?,
                );
            }
            "--keep-worktree" => parsed.keep_worktree = true,
            "--open-pr" => parsed.open_pr = true,
            "--preverify" => parsed.preverify = true,
            "--chau7" => parsed.chau7 = true,
            "--fix-version" => parsed.fix_version = true,
            "--with-gate" => parsed.with_gate = true,
            "--apply" => parsed.apply = true,
            "--reclaim-mcp" => parsed.reclaim_mcp = true,
            "--idle-hours" => {
                let value = iter
                    .next()
                    .ok_or(UsageError::Message("--idle-hours requires a value".into()))?;
                parsed.idle_hours = Some(value.parse().ok().filter(|hours| *hours > 0).ok_or(
                    UsageError::Message("--idle-hours must be a positive whole number".into()),
                )?);
            }
            "--fetch" => parsed.fetch = true,
            "--dry-run" => parsed.dry_run = true,
            "--detach" => parsed.detach = true,
            "--include-active-gate-cache" => parsed.include_active_gate_cache = true,
            "--exclude-orphans" => parsed.exclude_orphans = true,
            "--full-scan" => parsed.full_scan = true,
            "--service-directory" | "--request-key" | "--deadline-ms" => {
                if parsed
                    .given_flags
                    .iter()
                    .filter(|flag| *flag == arg)
                    .count()
                    != 1
                {
                    return Err(UsageError::Message(format!("{arg} must not be repeated")));
                }
                let value = iter
                    .next()
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| {
                        UsageError::Message(format!("{arg} requires a nonempty value"))
                    })?;
                match arg.as_str() {
                    "--service-directory" => parsed.service_directory = Some(value.into()),
                    "--request-key" => parsed.request_key = Some(value.clone()),
                    _ => {
                        parsed.deadline_ms = Some(value.parse().map_err(|_| {
                            UsageError::Message(
                                "--deadline-ms requires integer UTC milliseconds".into(),
                            )
                        })?)
                    }
                }
            }
            "--measure" => parsed.measure = true,
            "--timings" => parsed.timings = true,
            "--from-provider" => parsed.from_provider = true,
            "--worktree-policy" => parsed.worktree_policy = true,
            "--report-existing" => parsed.report_existing = true,
            "--no-wait" => parsed.no_wait = true,
            "--inspect-remote" => parsed.inspect_remote = true,
            "--queue-timeout" => {
                let value = iter.next().ok_or(UsageError::Message(
                    "--queue-timeout requires a value in seconds".into(),
                ))?;
                parsed.queue_timeout_seconds = Some(value.parse().map_err(|_| {
                    UsageError::Message(
                        "--queue-timeout must be an integer number of seconds".into(),
                    )
                })?);
            }
            "--destructive" => parsed.destructive = true,
            flag @ ("--merge-method" | "--poll-seconds" | "--checks-timeout" | "--main-timeout"
            | "--dispatch-after" | "--gates-workflow") => {
                let value = iter
                    .next()
                    .ok_or(UsageError::Message(format!("{flag} requires a value")))?;
                parsed.merge_chain.set(flag, value)?;
            }
            "--allow-parallel" => parsed.allow_parallel = true,
            "--sync-integration" => parsed.sync_integration = true,
            "--allow-main-checkout" => parsed.allow_main_checkout = true,
            "--no-cache" => parsed.no_cache = true,
            // Accepted for compatibility: every submit verifies only.
            "--verify-only" => {}
            "--probe" => parsed.probe = true,
            "--only" => {
                parsed.only = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--only requires a gate name".into()))?
                        .clone(),
                )
            }
            "--stdout" => parsed.stdout = true,
            "--wait" => {
                parsed.wait = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--wait requires a duration".into()))?
                        .clone(),
                )
            }
            "--grant-out" => {
                parsed.grant_out = Some(PathBuf::from(
                    iter.next()
                        .ok_or(UsageError::Message("--grant-out requires a path".into()))?,
                ))
            }
            "--cleanup-command" => {
                parsed.cleanup_command = Some(
                    iter.next()
                        .ok_or(UsageError::Message(
                            "--cleanup-command requires a shell command".into(),
                        ))?
                        .clone(),
                )
            }
            "--include-task" => parsed.include_task = true,
            "--include-drafts" => parsed.include_drafts = true,
            "--include-existing" => parsed.include_existing = true,
            "--auto-watch" => parsed.auto_watch = true,
            "--exclude-authors" => {
                parsed.exclude_authors = Some(
                    iter.next()
                        .ok_or(UsageError::Message(
                            "--exclude-authors requires a comma-separated list of logins".into(),
                        ))?
                        .clone(),
                );
            }
            "--repo-watch" => {
                let value = iter
                    .next()
                    .ok_or(UsageError::Message("--repo-watch requires a value".into()))?;
                parsed.repo_watch_id = Some(value.parse().map_err(|_| {
                    UsageError::Message(
                        "--repo-watch must be an integer repository watch id".into(),
                    )
                })?);
            }
            "--offline" => parsed.offline = true,
            "--require" => {
                parsed.required_mode = Some(
                    iter.next()
                        .ok_or(UsageError::Message(
                            "--require requires a readiness level".into(),
                        ))?
                        .clone(),
                )
            }
            "--replace-stale" => parsed.replace_stale = true,
            "--take-over" => parsed.take_over = true,
            "--unstack" => parsed.unstack = true,
            "--stack-on" => {
                let value = iter.next().ok_or(UsageError::Message(
                    "--stack-on requires a session id".into(),
                ))?;
                parsed.stack_on = Some(value.parse().map_err(|_| {
                    UsageError::Message("--stack-on must be an integer session id".into())
                })?);
            }
            "--path" => parsed.planned_paths.push(
                iter.next()
                    .ok_or(UsageError::Message(
                        "--path requires a repository-relative path".into(),
                    ))?
                    .clone(),
            ),
            // Repeatable: a session may name several targets up front.
            // `--scope` is already the coordinated-operation resource, so the
            // session's own targets are claimed, parallel to `leases claim`.
            "--claim" => parsed.declared_scopes.push(
                iter.next()
                    .ok_or(UsageError::Message(
                        "--claim requires kind:value[=operation], e.g. symbol:Name=replace".into(),
                    ))?
                    .clone(),
            ),
            "--kind" => {
                parsed.kind = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--kind requires a value".into()))?
                        .clone(),
                )
            }
            "--keep-days" => {
                let value = iter
                    .next()
                    .ok_or(UsageError::Message("--keep-days requires a value".into()))?;
                parsed.keep_days =
                    Some(value.parse().map_err(|_| {
                        UsageError::Message("--keep-days must be an integer".into())
                    })?);
            }
            "--seconds" => {
                let value = iter
                    .next()
                    .ok_or(UsageError::Message("--seconds requires a value".into()))?;
                parsed.seconds = Some(value.parse().map_err(|_| {
                    UsageError::Message("--seconds must be a non-negative integer".into())
                })?);
            }
            "--days" => {
                // `0` is meaningful and not a typo: it asks for all recorded
                // history, which is expressed as having no window at all.
                let value = iter
                    .next()
                    .ok_or(UsageError::Message("--days requires a value".into()))?;
                parsed.days = Some(value.parse().map_err(|_| {
                    UsageError::Message("--days must be a non-negative integer".into())
                })?);
            }
            "--scorecard" => {
                parsed.scorecard = Some(
                    iter.next()
                        .ok_or(UsageError::Message(
                            "--scorecard requires a pinned comparison JSON object".into(),
                        ))?
                        .clone(),
                );
            }
            "--window" => {
                parsed.window = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--window requires a duration".into()))?
                        .clone(),
                );
            }
            "--format" => {
                parsed.output_format = Some(
                    iter.next()
                        .ok_or(UsageError::Message(
                            "--format requires json or table".into(),
                        ))?
                        .clone(),
                );
            }
            "--session-limit" => {
                let value = iter.next().ok_or(UsageError::Message(
                    "--session-limit requires a value".into(),
                ))?;
                parsed.session_limit = Some(value.parse().map_err(|_| {
                    UsageError::Message("--session-limit must be a non-negative integer".into())
                })?);
            }
            "--pull-request-limit" => {
                let value = iter.next().ok_or(UsageError::Message(
                    "--pull-request-limit requires a value".into(),
                ))?;
                parsed.pull_request_limit = Some(value.parse().map_err(|_| {
                    UsageError::Message(
                        "--pull-request-limit must be a non-negative integer".into(),
                    )
                })?);
            }
            "--upstream" => {
                parsed.upstream = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--upstream requires a ref".into()))?
                        .clone(),
                )
            }
            "--base" => {
                parsed.base = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--base requires a ref".into()))?
                        .clone(),
                )
            }
            "--lane" => {
                parsed.lane = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--lane requires a lane".into()))?
                        .clone(),
                )
            }
            "--head" => {
                parsed.head = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--head requires a ref".into()))?
                        .clone(),
                )
            }
            "--tabs-file" => {
                parsed.tabs_file = Some(PathBuf::from(
                    iter.next()
                        .ok_or(UsageError::Message("--tabs-file requires a path".into()))?
                        .clone(),
                ));
            }
            "--type" => {
                parsed.review_type = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--type requires a review type".into()))?
                        .clone(),
                )
            }
            "--state" => {
                parsed.review_state = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--state requires a state".into()))?
                        .clone(),
                )
            }
            "--note" => {
                parsed.note = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--note requires text".into()))?
                        .clone(),
                )
            }
            "--verdict" => {
                parsed.verdict = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--verdict requires a value".into()))?
                        .clone(),
                )
            }
            "--completed-for-commit" => {
                parsed.completed_for_commit = Some(
                    iter.next()
                        .ok_or(UsageError::Message(
                            "--completed-for-commit requires a commit".into(),
                        ))?
                        .clone(),
                )
            }
            "--reviewer-provider" => {
                parsed.reviewer_provider = Some(
                    iter.next()
                        .ok_or(UsageError::Message(
                            "--reviewer-provider requires a provider".into(),
                        ))?
                        .clone(),
                )
            }
            "--reviewer-model" => {
                parsed.reviewer_model = Some(
                    iter.next()
                        .ok_or(UsageError::Message(
                            "--reviewer-model requires a model".into(),
                        ))?
                        .clone(),
                )
            }
            "--resolution-file" => {
                parsed.resolution_file = Some(PathBuf::from(
                    iter.next()
                        .ok_or(UsageError::Message(
                            "--resolution-file requires a path".into(),
                        ))?
                        .clone(),
                ))
            }
            "--write-resolution-template" => {
                parsed.write_resolution_template = Some(PathBuf::from(iter.next().ok_or(
                    UsageError::Message("--write-resolution-template requires a path".into()),
                )?))
            }
            "--worktree" => {
                parsed.worktree = Some(PathBuf::from(
                    iter.next()
                        .ok_or(UsageError::Message("--worktree requires a path".into()))?
                        .clone(),
                ))
            }
            "--commits" => {
                parsed.commits = Some(
                    iter.next()
                        .ok_or(UsageError::Message(
                            "--commits requires a range such as <from>..<to>".into(),
                        ))?
                        .clone(),
                )
            }
            "--fingerprint" => {
                parsed.fingerprint = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--fingerprint requires a value".into()))?
                        .clone(),
                )
            }
            "--body-file" => {
                parsed.body_file = Some(PathBuf::from(
                    iter.next()
                        .ok_or(UsageError::Message("--body-file requires a path".into()))?
                        .clone(),
                ))
            }
            "--label" => parsed.labels.push(
                iter.next()
                    .ok_or(UsageError::Message("--label requires a value".into()))?
                    .clone(),
            ),
            "--resolve" => parsed.resolve = true,
            "--failed" => parsed.outcome_failed = true,
            "--recovered" => parsed.outcome_recovered = true,
            "--source" => {
                parsed.outcome_source = Some(
                    iter.next()
                        .ok_or(UsageError::Message(
                            "--source requires <kind>:<name>".into(),
                        ))?
                        .clone(),
                )
            }
            "--key" => {
                parsed.outcome_key = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--key requires a value".into()))?
                        .clone(),
                )
            }
            "--title" => {
                parsed.title = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--title requires a value".into()))?
                        .clone(),
                )
            }
            "--output" => {
                parsed.output = Some(PathBuf::from(
                    iter.next()
                        .ok_or(UsageError::Message("--output requires a path".into()))?
                        .clone(),
                ))
            }
            "--form" => {
                parsed.form = Some(PathBuf::from(
                    iter.next()
                        .ok_or(UsageError::Message("--form requires a path".into()))?
                        .clone(),
                ))
            }
            "--task" | "--set" => {
                let text = iter
                    .next()
                    .ok_or(UsageError::Message(format!("{arg} requires a value")))?
                    .trim();
                if text.is_empty() {
                    return Err(UsageError::Message(format!(
                        "{arg} cannot be blank: say what the session is for"
                    )));
                }
                parsed.task = Some(text.to_owned());
            }
            "--broker-bin" => {
                parsed.broker_bin = Some(PathBuf::from(iter.next().ok_or_else(|| {
                    UsageError::Message("--broker-bin requires an absolute router path".into())
                })?));
            }
            "--cmd" => {
                parsed.cmd = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--cmd requires a value".into()))?
                        .clone(),
                )
            }
            "--target" => {
                parsed.target = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--target requires a value".into()))?
                        .clone(),
                )
            }
            "--repo" => {
                parsed.repository = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--repo requires owner/name".into()))?
                        .clone(),
                )
            }
            "--repo-name" => {
                parsed.repo_name = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--repo-name requires a value".into()))?
                        .clone(),
                )
            }
            "--tab-name" => {
                parsed.tab_name = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--tab-name requires a value".into()))?
                        .clone(),
                )
            }
            "--short-name" => {
                parsed.short_name = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--short-name requires a value".into()))?
                        .clone(),
                )
            }
            "--ai-provider" => {
                parsed.ai_provider = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--ai-provider requires a value".into()))?
                        .clone(),
                )
            }
            "--scope" => {
                parsed.scope = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--scope requires a value".into()))?
                        .clone(),
                )
            }
            "--effect" => {
                parsed.effect = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--effect requires a value".into()))?
                        .clone(),
                )
            }
            "--outcome" => {
                parsed.outcome = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--outcome requires a value".into()))?
                        .clone(),
                )
            }
            "--status" => {
                parsed.status = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--status requires a value".into()))?
                        .clone(),
                )
            }
            "--provider" => {
                parsed.provider = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--provider requires a value".into()))?
                        .clone(),
                )
            }
            "--adapter" => {
                parsed.adapter = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--adapter requires a value".into()))?
                        .clone(),
                )
            }
            "--worker" => {
                parsed.worker = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--worker requires a value".into()))?
                        .clone(),
                )
            }
            "--policy" => {
                parsed.policy = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--policy requires a value".into()))?
                        .clone(),
                )
            }
            "--error-code" => {
                parsed.error_code = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--error-code requires a value".into()))?
                        .clone(),
                )
            }
            "--watch" => {
                let value = iter
                    .next()
                    .ok_or(UsageError::Message("--watch requires a value".into()))?;
                parsed.watch_id = Some(value.parse().map_err(|_| {
                    UsageError::Message("--watch must be an integer watch id".into())
                })?);
            }
            "--generation" => {
                let value = iter
                    .next()
                    .ok_or(UsageError::Message("--generation requires a value".into()))?;
                parsed.generation =
                    Some(value.parse().map_err(|_| {
                        UsageError::Message("--generation must be an integer".into())
                    })?);
            }
            "--events" => {
                parsed.events = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--events requires a value".into()))?
                        .clone(),
                )
            }
            "--reason" => {
                parsed.reason = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--reason requires a value".into()))?
                        .clone(),
                )
            }
            "--agent" => {
                parsed.agent = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--agent requires a value".into()))?
                        .clone(),
                )
            }
            "--pr" => {
                let value = iter
                    .next()
                    .ok_or(UsageError::Message("--pr requires a value".into()))?;
                parsed.pr_number = Some(value.parse().map_err(|_| {
                    UsageError::Message("--pr must be an integer PR number".into())
                })?);
            }
            "--pull-request" => {
                let value = iter.next().ok_or(UsageError::Message(
                    "--pull-request requires a positive integer".into(),
                ))?;
                let number = value.parse::<i64>().map_err(|_| {
                    UsageError::Message("--pull-request must be a positive integer".into())
                })?;
                if number <= 0 {
                    return Err(UsageError::Message(
                        "--pull-request must be a positive integer".into(),
                    ));
                }
                parsed.pull_request = Some(number);
            }
            "--session" => {
                let value = iter
                    .next()
                    .ok_or(UsageError::Message("--session requires a value".into()))?;
                parsed.session = Some(value.parse().map_err(|_| {
                    UsageError::Message("--session must be an integer session id".into())
                })?);
            }
            "--receipt" => {
                parsed.exec_receipt = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--receipt requires a value".into()))?
                        .clone(),
                );
            }
            "--ref-write-acknowledged" => parsed.ref_write_acknowledged = true,
            "--cross-session" => {
                let value = iter.next().ok_or(UsageError::Message(
                    "--cross-session requires a session id".into(),
                ))?;
                parsed.cross_session = Some(value.parse().map_err(|_| {
                    UsageError::Message("--cross-session must be an integer session id".into())
                })?);
            }
            "--from" => {
                parsed.note_from = Some(
                    iter.next()
                        .ok_or(UsageError::Message(
                            "--from requires automation:<name>".into(),
                        ))?
                        .clone(),
                )
            }
            "--automation-id" => {
                let value = iter.next().ok_or(UsageError::Message(
                    "--automation-id requires a value".into(),
                ))?;
                parsed.automation_note_id = Some(value.parse().map_err(|_| {
                    UsageError::Message("--automation-id must be an integer note id".into())
                })?);
            }
            "--to-session" => {
                let value = iter
                    .next()
                    .ok_or(UsageError::Message("--to-session requires a value".into()))?;
                parsed.to_session = Some(value.parse().map_err(|_| {
                    UsageError::Message("--to-session must be an integer session id".into())
                })?);
            }
            "--id" => {
                let value = iter
                    .next()
                    .ok_or(UsageError::Message("--id requires a value".into()))?;
                parsed.note_id =
                    Some(value.parse().map_err(|_| {
                        UsageError::Message("--id must be an integer note id".into())
                    })?);
            }
            "--message" => {
                parsed.message = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--message requires a value".into()))?
                        .clone(),
                );
            }
            "--entry" => {
                let value = iter
                    .next()
                    .ok_or(UsageError::Message("--entry requires a value".into()))?;
                parsed.entry = Some(value.parse().map_err(|_| {
                    UsageError::Message("--entry must be an integer queue entry id".into())
                })?);
            }
            "--confirm" => {
                parsed.confirm = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--confirm requires a value".into()))?
                        .clone(),
                )
            }
            "--operation" => {
                let value = iter
                    .next()
                    .ok_or(UsageError::Message("--operation requires a value".into()))?;
                parsed.operation = Some(value.clone());
            }
            "--timeout" => {
                let value = iter
                    .next()
                    .ok_or(UsageError::Message("--timeout requires seconds".into()))?;
                parsed.timeout_seconds = Some(value.parse().map_err(|_| {
                    UsageError::Message("--timeout must be a whole number of seconds".into())
                })?);
            }
            "--ttl" => {
                let value = iter
                    .next()
                    .ok_or(UsageError::Message("--ttl requires a value".into()))?;
                parsed.ttl_seconds = Some(value.parse().map_err(|_| {
                    UsageError::Message("--ttl must be an integer number of seconds".into())
                })?);
            }
            "-h" | "--help" => return Err(UsageError::Help),
            other if other.starts_with('-') => {
                return Err(UsageError::Message(format!("unknown flag {other}")));
            }
            positional => parsed.positional.push(positional.to_string()),
        }
    }
    Ok(parsed)
}

#[cfg(test)]
mod tests;
