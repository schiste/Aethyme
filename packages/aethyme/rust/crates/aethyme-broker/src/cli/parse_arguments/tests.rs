//! What every flag sets, and what a missing or bad value is refused with.

use std::path::Path;

use super::*;

fn args(args: &[&str]) -> Vec<String> {
    args.iter().map(|arg| arg.to_string()).collect()
}

fn parsed(line: &[&str]) -> Parsed {
    match parse(&args(line)) {
        Ok(parsed) => parsed,
        Err(error) => panic!("{line:?}: {error:?}"),
    }
}

fn refusal(line: &[&str]) -> String {
    match parse(&args(line)) {
        Err(UsageError::Message(message)) => message,
        Err(other) => panic!("{line:?}: {other:?}"),
        Ok(_) => panic!("{line:?} was accepted"),
    }
}

type Switch = (&'static str, fn(&Parsed) -> bool);
type Text = (&'static str, fn(&Parsed) -> Option<&str>, &'static str);
type PathFlag = (&'static str, fn(&Parsed) -> Option<&Path>, &'static str);
type Number = (
    &'static str,
    fn(&Parsed) -> Option<String>,
    &'static str,
    &'static str,
);

#[rustfmt::skip]
const SWITCHES: &[Switch] = &[
    ("--json", |p| p.json),
    ("--json-output", |p| p.json),
    ("--non-interactive", |p| p.non_interactive),
    ("--summary", |p| p.summary),
    ("--compact", |p| p.compact),
    ("--session-view", |p| p.session_view),
    ("--full", |p| p.full),
    ("--plan", |p| p.push_plan),
    ("--refresh", |p| p.refresh),
    ("--follow", |p| p.follow),
    ("--detail", |p| p.detail),
    ("--active", |p| p.active),
    ("--force", |p| p.force),
    ("--check", |p| p.check),
    ("--dispatch", |p| p.dispatch),
    ("--reuse", |p| p.reuse),
    ("--new", |p| p.new_session),
    ("--adopt", |p| p.adopt),
    ("--all", |p| p.all),
    ("--all-cleaned", |p| p.all_cleaned),
    ("--archive", |p| p.archive),
    ("--batch", |p| p.cleanup_batch),
    ("--allow-adopted", |p| p.allow_adopted),
    ("--archive-ignored-directories", |p| p.archive_ignored_directories),
    ("--retire", |p| p.retire),
    ("--abandon", |p| p.abandon),
    ("--keep-worktree", |p| p.keep_worktree),
    ("--open-pr", |p| p.open_pr),
    ("--preverify", |p| p.preverify),
    ("--chau7", |p| p.chau7),
    ("--fix-version", |p| p.fix_version),
    ("--with-gate", |p| p.with_gate),
    ("--apply", |p| p.apply),
    ("--reclaim-mcp", |p| p.reclaim_mcp),
    ("--fetch", |p| p.fetch),
    ("--dry-run", |p| p.dry_run),
    ("--detach", |p| p.detach),
    ("--include-active-gate-cache", |p| p.include_active_gate_cache),
    ("--exclude-orphans", |p| p.exclude_orphans),
    ("--full-scan", |p| p.full_scan),
    ("--measure", |p| p.measure),
    ("--timings", |p| p.timings),
    ("--from-provider", |p| p.from_provider),
    ("--worktree-policy", |p| p.worktree_policy),
    ("--report-existing", |p| p.report_existing),
    ("--no-wait", |p| p.no_wait),
    ("--inspect-remote", |p| p.inspect_remote),
    ("--destructive", |p| p.destructive),
    ("--allow-parallel", |p| p.allow_parallel),
    ("--sync-integration", |p| p.sync_integration),
    ("--allow-main-checkout", |p| p.allow_main_checkout),
    ("--no-cache", |p| p.no_cache),
    ("--probe", |p| p.probe),
    ("--stdout", |p| p.stdout),
    ("--include-task", |p| p.include_task),
    ("--include-drafts", |p| p.include_drafts),
    ("--include-existing", |p| p.include_existing),
    ("--auto-watch", |p| p.auto_watch),
    ("--offline", |p| p.offline),
    ("--replace-stale", |p| p.replace_stale),
    ("--take-over", |p| p.take_over),
    ("--unstack", |p| p.unstack),
    ("--resolve", |p| p.resolve),
    ("--failed", |p| p.outcome_failed),
    ("--recovered", |p| p.outcome_recovered),
    ("--ref-write-acknowledged", |p| p.ref_write_acknowledged),
];

#[rustfmt::skip]
const TEXTS: &[Text] = &[
    ("--since-revision", |p| p.status_revision.as_deref(), "--since-revision requires a value"),
    ("--only", |p| p.only.as_deref(), "--only requires a gate name"),
    ("--wait", |p| p.wait.as_deref(), "--wait requires a duration"),
    ("--cleanup-command", |p| p.cleanup_command.as_deref(), "--cleanup-command requires a shell command"),
    ("--exclude-authors", |p| p.exclude_authors.as_deref(), "--exclude-authors requires a comma-separated list of logins"),
    ("--require", |p| p.required_mode.as_deref(), "--require requires a readiness level"),
    ("--kind", |p| p.kind.as_deref(), "--kind requires a value"),
    ("--scorecard", |p| p.scorecard.as_deref(), "--scorecard requires a pinned comparison JSON object"),
    ("--window", |p| p.window.as_deref(), "--window requires a duration"),
    ("--format", |p| p.output_format.as_deref(), "--format requires json or table"),
    ("--upstream", |p| p.upstream.as_deref(), "--upstream requires a ref"),
    ("--base", |p| p.base.as_deref(), "--base requires a ref"),
    ("--lane", |p| p.lane.as_deref(), "--lane requires a lane"),
    ("--head", |p| p.head.as_deref(), "--head requires a ref"),
    ("--type", |p| p.review_type.as_deref(), "--type requires a review type"),
    ("--state", |p| p.review_state.as_deref(), "--state requires a state"),
    ("--note", |p| p.note.as_deref(), "--note requires text"),
    ("--verdict", |p| p.verdict.as_deref(), "--verdict requires a value"),
    ("--completed-for-commit", |p| p.completed_for_commit.as_deref(), "--completed-for-commit requires a commit"),
    ("--reviewer-provider", |p| p.reviewer_provider.as_deref(), "--reviewer-provider requires a provider"),
    ("--reviewer-model", |p| p.reviewer_model.as_deref(), "--reviewer-model requires a model"),
    ("--commits", |p| p.commits.as_deref(), "--commits requires a range such as <from>..<to>"),
    ("--fingerprint", |p| p.fingerprint.as_deref(), "--fingerprint requires a value"),
    ("--source", |p| p.outcome_source.as_deref(), "--source requires <kind>:<name>"),
    ("--key", |p| p.outcome_key.as_deref(), "--key requires a value"),
    ("--title", |p| p.title.as_deref(), "--title requires a value"),
    ("--cmd", |p| p.cmd.as_deref(), "--cmd requires a value"),
    ("--target", |p| p.target.as_deref(), "--target requires a value"),
    ("--repo", |p| p.repository.as_deref(), "--repo requires owner/name"),
    ("--repo-name", |p| p.repo_name.as_deref(), "--repo-name requires a value"),
    ("--tab-name", |p| p.tab_name.as_deref(), "--tab-name requires a value"),
    ("--short-name", |p| p.short_name.as_deref(), "--short-name requires a value"),
    ("--ai-provider", |p| p.ai_provider.as_deref(), "--ai-provider requires a value"),
    ("--scope", |p| p.scope.as_deref(), "--scope requires a value"),
    ("--effect", |p| p.effect.as_deref(), "--effect requires a value"),
    ("--outcome", |p| p.outcome.as_deref(), "--outcome requires a value"),
    ("--status", |p| p.status.as_deref(), "--status requires a value"),
    ("--provider", |p| p.provider.as_deref(), "--provider requires a value"),
    ("--adapter", |p| p.adapter.as_deref(), "--adapter requires a value"),
    ("--worker", |p| p.worker.as_deref(), "--worker requires a value"),
    ("--policy", |p| p.policy.as_deref(), "--policy requires a value"),
    ("--error-code", |p| p.error_code.as_deref(), "--error-code requires a value"),
    ("--events", |p| p.events.as_deref(), "--events requires a value"),
    ("--reason", |p| p.reason.as_deref(), "--reason requires a value"),
    ("--agent", |p| p.agent.as_deref(), "--agent requires a value"),
    ("--receipt", |p| p.exec_receipt.as_deref(), "--receipt requires a value"),
    ("--from", |p| p.note_from.as_deref(), "--from requires automation:<name>"),
    ("--message", |p| p.message.as_deref(), "--message requires a value"),
    ("--confirm", |p| p.confirm.as_deref(), "--confirm requires a value"),
    ("--operation", |p| p.operation.as_deref(), "--operation requires a value"),
];

#[rustfmt::skip]
const PATHS: &[PathFlag] = &[
    ("--grant-out", |p| p.grant_out.as_deref(), "--grant-out requires a path"),
    ("--tabs-file", |p| p.tabs_file.as_deref(), "--tabs-file requires a path"),
    ("--resolution-file", |p| p.resolution_file.as_deref(), "--resolution-file requires a path"),
    ("--write-resolution-template", |p| p.write_resolution_template.as_deref(), "--write-resolution-template requires a path"),
    ("--worktree", |p| p.worktree.as_deref(), "--worktree requires a path"),
    ("--body-file", |p| p.body_file.as_deref(), "--body-file requires a path"),
    ("--output", |p| p.output.as_deref(), "--output requires a path"),
    ("--form", |p| p.form.as_deref(), "--form requires a path"),
    ("--broker-bin", |p| p.broker_bin.as_deref(), "--broker-bin requires an absolute router path"),
];

#[rustfmt::skip]
const NUMBERS: &[Number] = &[
    ("--since", |p| p.since.map(|n| n.to_string()), "--since requires a value", "--since must be an integer event id"),
    ("--before", |p| p.before.map(|n| n.to_string()), "--before requires a value", "--before must be an integer operation id"),
    ("--max-minutes", |p| p.max_minutes.map(|n| n.to_string()), "--max-minutes requires a value", "--max-minutes must be a positive integer"),
    ("--limit", |p| p.limit.map(|n| n.to_string()), "--limit requires a value", "--limit must be a positive integer"),
    ("--closed-before-ms", |p| p.closed_before_ms.map(|n| n.to_string()), "--closed-before-ms requires a value", "--closed-before-ms must be a UTC timestamp in milliseconds"),
    ("--after-session", |p| p.cleanup_after_session.map(|n| n.to_string()), "--after-session requires a value", "--after-session must be a non-negative session id"),
    ("--queue-timeout", |p| p.queue_timeout_seconds.map(|n| n.to_string()), "--queue-timeout requires a value in seconds", "--queue-timeout must be an integer number of seconds"),
    ("--repo-watch", |p| p.repo_watch_id.map(|n| n.to_string()), "--repo-watch requires a value", "--repo-watch must be an integer repository watch id"),
    ("--stack-on", |p| p.stack_on.map(|n| n.to_string()), "--stack-on requires a session id", "--stack-on must be an integer session id"),
    ("--keep-days", |p| p.keep_days.map(|n| n.to_string()), "--keep-days requires a value", "--keep-days must be an integer"),
    ("--seconds", |p| p.seconds.map(|n| n.to_string()), "--seconds requires a value", "--seconds must be a non-negative integer"),
    ("--days", |p| p.days.map(|n| n.to_string()), "--days requires a value", "--days must be a non-negative integer"),
    ("--session-limit", |p| p.session_limit.map(|n| n.to_string()), "--session-limit requires a value", "--session-limit must be a non-negative integer"),
    ("--pull-request-limit", |p| p.pull_request_limit.map(|n| n.to_string()), "--pull-request-limit requires a value", "--pull-request-limit must be a non-negative integer"),
    ("--watch", |p| p.watch_id.map(|n| n.to_string()), "--watch requires a value", "--watch must be an integer watch id"),
    ("--generation", |p| p.generation.map(|n| n.to_string()), "--generation requires a value", "--generation must be an integer"),
    ("--pr", |p| p.pr_number.map(|n| n.to_string()), "--pr requires a value", "--pr must be an integer PR number"),
    ("--session", |p| p.session.map(|n| n.to_string()), "--session requires a value", "--session must be an integer session id"),
    ("--cross-session", |p| p.cross_session.map(|n| n.to_string()), "--cross-session requires a session id", "--cross-session must be an integer session id"),
    ("--automation-id", |p| p.automation_note_id.map(|n| n.to_string()), "--automation-id requires a value", "--automation-id must be an integer note id"),
    ("--to-session", |p| p.to_session.map(|n| n.to_string()), "--to-session requires a value", "--to-session must be an integer session id"),
    ("--id", |p| p.note_id.map(|n| n.to_string()), "--id requires a value", "--id must be an integer note id"),
    ("--entry", |p| p.entry.map(|n| n.to_string()), "--entry requires a value", "--entry must be an integer queue entry id"),
    ("--timeout", |p| p.timeout_seconds.map(|n| n.to_string()), "--timeout requires seconds", "--timeout must be a whole number of seconds"),
    ("--ttl", |p| p.ttl_seconds.map(|n| n.to_string()), "--ttl requires a value", "--ttl must be an integer number of seconds"),
];

#[test]
fn an_empty_line_sets_nothing() {
    let empty = parsed(&[]);
    for (flag, on) in SWITCHES {
        assert!(!on(&empty), "{flag}");
    }
    for (flag, get, _) in TEXTS {
        assert_eq!(get(&empty), None, "{flag}");
    }
    for (flag, get, _) in PATHS {
        assert_eq!(get(&empty), None, "{flag}");
    }
    for (flag, get, ..) in NUMBERS {
        assert_eq!(get(&empty), None, "{flag}");
    }
    assert!(empty.positional.is_empty());
    assert!(empty.given_flags.is_empty());
    assert!(empty.exec_command.is_empty());
    assert!(empty.planned_paths.is_empty());
    assert!(empty.declared_scopes.is_empty());
    assert!(empty.labels.is_empty());
    assert!(empty.task.is_none());
    assert!(empty.duplicate_of.is_none());
    assert!(empty.idle_hours.is_none());
    assert!(empty.pull_request.is_none());
    assert!(empty.service_directory.is_none());
    assert!(empty.request_key.is_none());
    assert!(empty.deadline_ms.is_none());
    assert!(empty.read_only_compatibility.is_none());
    assert!(!empty.read_only_snapshot);
    assert!(!empty.routine_status_snapshot);
}

#[test]
fn each_switch_turns_on_its_own_field_only() {
    for (flag, on) in SWITCHES {
        let result = parsed(&[flag]);
        assert!(on(&result), "{flag}");
        assert_eq!(result.given_flags, [*flag]);
        assert!(result.positional.is_empty(), "{flag}");
        for (other, other_on) in SWITCHES {
            // Two spellings of one switch share a field.
            let same = other == flag || (other.starts_with("--json") && flag.starts_with("--json"));
            assert_eq!(other_on(&result), same, "{flag} then {other}");
        }
    }
}

#[test]
fn verify_only_is_accepted_and_changes_nothing() {
    let result = parsed(&["--verify-only", "after"]);
    assert_eq!(result.given_flags, ["--verify-only"]);
    assert_eq!(result.positional, ["after"]);
}

#[test]
fn each_text_flag_takes_the_next_argument_whatever_it_looks_like() {
    for (flag, get, missing) in TEXTS {
        let result = parsed(&[flag, "--json", "after"]);
        assert_eq!(get(&result), Some("--json"), "{flag}");
        assert!(!result.json, "{flag}");
        assert_eq!(result.given_flags, [*flag]);
        assert_eq!(result.positional, ["after"]);
        assert_eq!(refusal(&[flag]), *missing);
    }
}

#[test]
fn each_path_flag_takes_the_next_argument() {
    for (flag, get, missing) in PATHS {
        let result = parsed(&[flag, "dir/file"]);
        assert_eq!(get(&result), Some(Path::new("dir/file")), "{flag}");
        assert_eq!(result.given_flags, [*flag]);
        assert!(result.positional.is_empty(), "{flag}");
        assert_eq!(refusal(&[flag]), *missing);
    }
}

#[test]
fn each_number_flag_parses_its_value_or_says_what_it_wants() {
    for (flag, get, missing, invalid) in NUMBERS {
        let result = parsed(&[flag, "7"]);
        assert_eq!(get(&result).as_deref(), Some("7"), "{flag}");
        assert_eq!(result.given_flags, [*flag]);
        assert!(result.positional.is_empty(), "{flag}");
        assert_eq!(refusal(&[flag]), *missing);
        assert_eq!(refusal(&[flag, "seven"]), *invalid);
    }
}

#[test]
fn repeated_values_accumulate_in_order() {
    let result = parsed(&[
        "--path", "a", "--claim", "symbol:A", "--label", "x", "--path", "b", "--claim", "symbol:B",
        "--label", "y",
    ]);
    assert_eq!(result.planned_paths, ["a", "b"]);
    assert_eq!(result.declared_scopes, ["symbol:A", "symbol:B"]);
    assert_eq!(result.labels, ["x", "y"]);
    assert_eq!(
        refusal(&["--path"]),
        "--path requires a repository-relative path"
    );
    assert_eq!(
        refusal(&["--claim"]),
        "--claim requires kind:value[=operation], e.g. symbol:Name=replace"
    );
    assert_eq!(refusal(&["--label"]), "--label requires a value");
}

#[test]
fn a_later_value_replaces_an_earlier_one() {
    let result = parsed(&["--session", "1", "--session", "2"]);
    assert_eq!(result.session, Some(2));
    assert_eq!(result.given_flags, ["--session", "--session"]);
}

#[test]
fn a_task_is_trimmed_and_may_not_be_blank() {
    for flag in ["--task", "--set"] {
        assert_eq!(
            parsed(&[flag, "  fix it  "]).task.as_deref(),
            Some("fix it")
        );
        assert_eq!(refusal(&[flag]), format!("{flag} requires a value"));
        assert_eq!(
            refusal(&[flag, "   "]),
            format!("{flag} cannot be blank: say what the session is for")
        );
    }
}

#[test]
fn counts_that_must_be_positive_refuse_zero() {
    assert_eq!(parsed(&["--duplicate-of", "3"]).duplicate_of, Some(3));
    for line in [
        &["--duplicate-of"][..],
        &["--duplicate-of", "0"],
        &["--duplicate-of", "x"],
    ] {
        assert_eq!(
            refusal(line),
            "--duplicate-of requires a positive session id"
        );
    }
    assert_eq!(parsed(&["--idle-hours", "4"]).idle_hours, Some(4));
    assert_eq!(refusal(&["--idle-hours"]), "--idle-hours requires a value");
    for value in ["0", "x"] {
        assert_eq!(
            refusal(&["--idle-hours", value]),
            "--idle-hours must be a positive whole number"
        );
    }
    assert_eq!(parsed(&["--units", "4"]).units, Some(4));
    assert_eq!(refusal(&["--units"]), "--units requires a value");
    assert_eq!(
        refusal(&["--units", "0"]),
        "--units must be a positive whole number"
    );
    assert_eq!(parsed(&["--pull-request", "9"]).pull_request, Some(9));
    assert_eq!(
        refusal(&["--pull-request"]),
        "--pull-request requires a positive integer"
    );
    for value in ["0", "-1", "x"] {
        assert_eq!(
            refusal(&["--pull-request", value]),
            "--pull-request must be a positive integer"
        );
    }
}

#[test]
fn request_identity_flags_are_nonempty_and_given_once() {
    let result = parsed(&[
        "--service-directory",
        "dir",
        "--request-key",
        "key",
        "--deadline-ms",
        "12",
    ]);
    assert_eq!(result.service_directory.as_deref(), Some(Path::new("dir")));
    assert_eq!(result.request_key.as_deref(), Some("key"));
    assert_eq!(result.deadline_ms, Some(12));
    assert_eq!(
        result.given_flags,
        ["--service-directory", "--request-key", "--deadline-ms"]
    );
    for flag in ["--service-directory", "--request-key", "--deadline-ms"] {
        let nonempty = format!("{flag} requires a nonempty value");
        assert_eq!(refusal(&[flag]), nonempty);
        assert_eq!(refusal(&[flag, ""]), nonempty);
        // The repeat is refused before its value is read.
        assert_eq!(
            refusal(&[flag, "1", flag]),
            format!("{flag} must not be repeated")
        );
    }
    assert_eq!(
        refusal(&["--deadline-ms", "soon"]),
        "--deadline-ms requires integer UTC milliseconds"
    );
}

#[test]
fn merge_chain_flags_are_checked_as_they_are_read() {
    let flags = [
        "--merge-method",
        "--poll-seconds",
        "--checks-timeout",
        "--main-timeout",
        "--dispatch-after",
        "--gates-workflow",
    ];
    for flag in flags {
        assert_eq!(refusal(&[flag]), format!("{flag} requires a value"));
    }
    for flag in &flags[1..5] {
        assert_eq!(parsed(&[flag, "5"]).given_flags, [*flag]);
        assert_eq!(
            refusal(&[flag, "soon"]),
            format!("{flag} must be a non-negative integer")
        );
    }
    assert_eq!(
        parsed(&["--merge-method", "squash"]).given_flags,
        ["--merge-method"]
    );
    assert_eq!(
        refusal(&["--merge-method", "octopus"]),
        "--merge-method must be merge, squash or rebase"
    );
    assert!(
        parsed(&["--gates-workflow", "ci.yml"])
            .positional
            .is_empty()
    );
}

#[test]
fn everything_after_the_separator_is_the_command_untouched() {
    let result = parsed(&["a", "--json", "--", "--help", "--nope", "b", "--"]);
    assert_eq!(result.positional, ["a"]);
    assert!(result.json);
    assert_eq!(result.exec_command, ["--help", "--nope", "b", "--"]);
    assert_eq!(result.given_flags, ["--json", "--"]);
}

#[test]
fn the_first_problem_in_argument_order_is_the_one_reported() {
    assert_eq!(refusal(&["--nope", "--session"]), "unknown flag --nope");
    assert_eq!(refusal(&["-x"]), "unknown flag -x");
    assert_eq!(
        refusal(&["--session", "x", "--nope"]),
        "--session must be an integer session id"
    );
    assert_eq!(
        refusal(&["--limit", "-1", "--help"]),
        "--limit must be a positive integer"
    );
    for line in [
        &["-h"][..],
        &["--help"],
        &["a", "--help", "--nope"],
        &["--json", "-h", "--session"],
    ] {
        assert!(
            matches!(parse(&args(line)), Err(UsageError::Help)),
            "{line:?}"
        );
    }
}
