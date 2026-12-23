//! Command telemetry: the allowlisted command label and the outcome and timing records.

mod evidence;
mod knowledge;
pub use knowledge::run_knowledge;
use std::cell::RefCell;

thread_local! {
    static COMMAND_METRIC_DETAILS: RefCell<Option<serde_json::Map<String, serde_json::Value>>> = const {
        RefCell::new(None)
    };
}

/// Attach command-specific fields to the metric written after this command
/// returns. The command runner takes and clears them exactly once.
pub(super) fn set_command_metric_details(details: serde_json::Value) {
    let Some(details) = details.as_object().cloned() else {
        return;
    };
    COMMAND_METRIC_DETAILS.with(|slot| *slot.borrow_mut() = Some(details));
}

fn take_command_metric_details() -> Option<serde_json::Map<String, serde_json::Value>> {
    COMMAND_METRIC_DETAILS.with(|slot| slot.borrow_mut().take())
}

/// Safe-by-construction command telemetry: the label is built ONLY from
/// an allowlist of known subcommand words, so positional values (paths,
/// session ids, task text) can never leak into the metrics file. Best
/// effort — any failure is silently ignored.
pub(super) const KNOWN_COMMAND_WORDS: &[&str] = &[
    "hook",
    "SessionStart",
    "UserPromptSubmit",
    "PreToolUse",
    "PostToolUse",
    "Stop",
    "adopt",
    "task",
    "commit",
    "start",
    "start-agent",
    "worktree-root",
    "exec",
    "exec-status",
    "git",
    "gh",
    "merge-chain",
    "operations",
    "stats",
    "blockers",
    "unblock",
    "advisories",
    "exposures",
    "note",
    "send",
    "list",
    "ack",
    "reconcile",
    "agents",
    "owners",
    "leases",
    "ownership",
    "export",
    "main-graph",
    "build",
    "proof",
    "resources",
    "console",
    "prepare",
    "claim",
    "release",
    "gates",
    "draft",
    "validate",
    "manifest",
    "scope",
    "affected",
    "semantic",
    "run",
    "pre-push",
    "hooks",
    "install",
    "uninstall",
    "pre-commit",
    "post-commit",
    "pr",
    "check",
    "submit",
    "advance",
    "push",
    "sync",
    "repair",
    "checkpoint",
    "representation",
    "scan",
    "record",
    "apply",
    "queue",
    "plan",
    "sync-integration",
    "no-cache",
    "integration",
    "status",
    "events",
    "prune",
    "metrics",
    "insights",
    "doctor",
    "quick-test",
    "trust",
    "verify-loop",
    "e2e",
    "finish",
    // `finish close` resolves to `close` before a label is built. Without
    // the word here every state-only close went unrecorded, which hid the
    // lifecycle that leaves a whole checkout behind per task.
    "close",
    "handoff",
    "report",
    "external-events",
    "deliveries",
    "subscribe",
    "complete",
    "review",
    "register",
    "request",
    "unlock",
    "reassign",
    "abandon",
    "ingest",
    "capture",
    "cleanup",
    "gc",
    // `gc __trash-catchup` (the worker's trash catch-up lane process) and
    // `gc trash drain`.
    "__trash-catchup",
    // `gc __retire-lane` (the worker's checkout retirement lane process).
    "__retire-lane",
    // The detached worker and the scheduled or operator sweep: until
    // 2026-12-22 both were labelled `gc`.
    "__continue-artifacts",
    "sweep",
    "trash",
    "storage",
    // `gc reclaim` resolves to `reclaim`. A plan attaches its phase timings
    // and counts, which is what records it; see `command_records_metric`.
    "reclaim",
    "certify",
    "readiness",
    "scaffold",
    "init",
];

fn known_command_word(word: &str) -> bool {
    KNOWN_COMMAND_WORDS.contains(&word)
        || super::surface::PUBLIC_VERBS
            .iter()
            .chain(super::surface::ADVANCED_VERBS)
            .any(|(name, _)| *name == word)
}

pub(super) fn safe_command_surface(args: &[String]) -> Option<String> {
    let first = args.first()?.as_str();
    if !known_command_word(first) {
        return None;
    }
    let mut words = vec![first];
    if let Some(second) = args.get(1).map(String::as_str)
        && known_command_word(second)
    {
        words.push(second);
    }
    Some(words.join("."))
}

/// Set when this invocation was a delivery poll that found nothing to claim
/// (#417). The PR monitor polls on a timer whether or not anything happened,
/// so these empty polls were most of the command history -- 79% of all
/// commands, about 130 an hour overnight with no session working -- and buried
/// the failures the history exists to show. A poll that claims, or fails, is
/// still recorded.
static IDLE_DELIVERY_POLL: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

pub(super) fn mark_idle_delivery_poll() {
    IDLE_DELIVERY_POLL.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Whether a successful invocation should leave no outcome event and no
/// metric line because it was an empty delivery poll.
pub(super) fn idle_delivery_poll(exit: u8) -> bool {
    exit == 0 && IDLE_DELIVERY_POLL.load(std::sync::atomic::Ordering::Relaxed)
}

thread_local! {
    static METRIC_REPOSITORY: RefCell<Option<std::path::PathBuf>> = const { RefCell::new(None) };
    static METRIC_SESSION_ID: std::cell::Cell<Option<i64>> = const { std::cell::Cell::new(None) };
    static WRAPPED_COMMAND_FAILURE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static OUTCOME_REASON: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Record the stable reason code of this command's refusal or failure. The
/// first reason set wins: the typed error that stopped the command, not a
/// later wrapper of it.
pub(super) fn set_outcome_reason(reason: impl Into<String>) {
    OUTCOME_REASON.with(|slot| {
        slot.borrow_mut().get_or_insert_with(|| reason.into());
    });
}

pub(super) fn clear_outcome_reason() {
    OUTCOME_REASON.with(|slot| *slot.borrow_mut() = None);
}

fn take_outcome_reason() -> Option<String> {
    OUTCOME_REASON.with(|slot| slot.borrow_mut().take())
}

/// Mark the current invocation's failure as the wrapped command's own exit,
/// not a broker failure. `exec` and `resources run` call this only when the
/// command ran, was not timed out, and the broker's own part succeeded.
pub(super) fn mark_wrapped_command_failure(signalled: bool) {
    WRAPPED_COMMAND_FAILURE.with(|flag| flag.set(true));
    set_outcome_reason(if signalled {
        crate::scoreboard::WRAPPED_COMMAND_SIGNALLED
    } else {
        crate::scoreboard::WRAPPED_COMMAND_FAILED
    });
}

pub(super) fn set_metric_session(id: i64) {
    super::interrupted::note_session(id);
    METRIC_SESSION_ID.with(|slot| slot.set(Some(id)));
}

/// Preserve the repository context of a command that can remove its own cwd.
pub(super) fn set_metric_repository(root: &std::path::Path) {
    super::interrupted::note_repository(root);
    METRIC_REPOSITORY.with(|path| *path.borrow_mut() = Some(root.to_path_buf()));
}

fn metric_session() -> Option<i64> {
    METRIC_SESSION_ID.with(std::cell::Cell::get)
}

fn take_wrapped_command_failure() -> bool {
    WRAPPED_COMMAND_FAILURE.with(|flag| flag.replace(false))
}

/// Longest failure message kept with a `broker.command.failed` event. Enough
/// for an error and its first cause; the full text went to stderr.
pub(super) const FAILURE_MESSAGE_MAX_CHARS: usize = 500;

/// `error` is the text the command printed as `Error: …`, when it printed
/// one. It is stored redacted and capped so a failure can be explained after
/// the terminal that showed it is gone.
pub(super) fn record_command_outcome(args: &[String], exit: u8, error: Option<&str>) {
    let wrapped_command_failure = take_wrapped_command_failure();
    if !command_records_outcome(args) {
        return;
    }
    let Some(surface) = safe_command_surface(args) else {
        return;
    };
    let Ok(cwd) =
        METRIC_REPOSITORY.with(|path| path.borrow().clone().map_or_else(std::env::current_dir, Ok))
    else {
        return;
    };
    let Ok(repo) = crate::GitRepo::discover(&cwd) else {
        return;
    };
    let Ok(main_root) = repo.main_root() else {
        return;
    };
    // `open_current_in_repo`, not `open_in_repo`: this is a metric, and a
    // metric may not create a repository's broker state or migrate it. The
    // repository here came from the process working directory, which for a
    // spawned test binary is a checkout nobody asked this command to touch
    // (#163).
    let Ok(Some(mut store)) = crate::BrokerStore::open_current_in_repo(&main_root) else {
        return;
    };
    let session_id = metric_session().or_else(|| session_for_metric(args, &store, &repo));
    if let Some(id) = session_id {
        set_metric_session(id);
    }
    let command_surface = format!("broker.{surface}");
    let failure_class = (exit != 0).then_some(match args.first().map(String::as_str) {
        _ if wrapped_command_failure => crate::scoreboard::WRAPPED_COMMAND_FAILED,
        Some("submit") => "submission_failed",
        Some("repair") => "recovery_failed",
        Some("git" | "gh") => "coordinated_operation_failed",
        _ => "command_failed",
    });
    let message = (exit != 0)
        .then_some(error)
        .flatten()
        .and_then(|error| crate::text_redaction::failure_message(error, FAILURE_MESSAGE_MAX_CHARS));
    let payload = crate::events::broker_command_outcome_payload(
        &command_surface,
        exit,
        failure_class,
        None,
        None,
        message.as_deref(),
    );
    let kind = if exit == 0 {
        crate::events::BROKER_COMMAND_SUCCEEDED
    } else {
        crate::events::BROKER_COMMAND_FAILED
    };
    crate::warn_unrecorded(
        "record the command outcome event",
        store.append_event(kind, session_id, Some(&payload)),
    );
}

/// The name of the process that ran this command: its parent's executable
/// name, so a caller that polls an expensive form can be identified. Only the
/// final path component is kept -- never arguments, never a directory -- and
/// it is cut to 64 characters of `[A-Za-z0-9._+-]`. `None` when unknown.
pub(super) fn caller_hint() -> Option<String> {
    #[cfg(unix)]
    {
        let raw = parent_process_name(std::os::unix::process::parent_id())?;
        sanitize_process_name(&raw)
    }
    #[cfg(not(unix))]
    {
        None
    }
}

#[cfg(target_os = "linux")]
fn parent_process_name(pid: u32) -> Option<String> {
    std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()
}

/// `ps -o comm=` prints the executable (on macOS its full path) without
/// arguments; only its last component survives `sanitize_process_name`.
#[cfg(all(unix, not(target_os = "linux")))]
fn parent_process_name(pid: u32) -> Option<String> {
    let output = std::process::Command::new("ps")
        .args(["-o", "comm=", "-p", &pid.to_string()])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

fn sanitize_process_name(raw: &str) -> Option<String> {
    let name = raw.trim().rsplit(['/', '\\']).next().unwrap_or_default();
    // A login shell is reported as `-zsh`.
    let name = name.trim_start_matches('-');
    let name: String = name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '+' | '-'))
        .take(64)
        .collect();
    (!name.is_empty()).then_some(name)
}

fn session_for_metric(
    args: &[String],
    store: &crate::BrokerStore,
    repo: &crate::GitRepo,
) -> Option<i64> {
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if arg == "--" {
            break;
        }
        if arg == "--session" {
            return args
                .next()?
                .parse::<i64>()
                .ok()
                .filter(|id| store.session(*id).is_ok());
        }
        if super::VALUE_FLAGS.contains(&arg.as_str()) {
            args.next();
        }
    }
    store
        .session_for_worktree(repo.root().to_string_lossy().as_ref())
        .ok()
        .flatten()
        .map(|session| session.id)
}

/// Record one command's cost. `output_bytes` counts stdout emitted through
/// `out!`; stderr is excluded because it carries diagnostics rather than the
/// payload an agent pays to read.
pub(super) fn record_command_metric(
    args: &[String],
    exit: u8,
    started: std::time::Instant,
    ended: std::time::Instant,
    output_bytes: u64,
    spans: &crate::phase_telemetry::Recorder,
) {
    let session_id = METRIC_SESSION_ID.with(|slot| slot.take());
    let repository = METRIC_REPOSITORY.with(|path| path.take());
    let duration_ms = (ended - started).as_millis() as i64;
    let details = take_command_metric_details();
    let outcome_reason = take_outcome_reason();
    // Inspection commands are contractually side-effect free: the CLI documents
    // "never writes broker state or command telemetry" and `external_events_cli`
    // asserts the metrics file is byte-identical across them. That invariant
    // also hides the commands that dominate agent token cost, because reads are
    // the frequent, expensive ones. Measuring them is therefore opt-in: unset,
    // nothing changes; set, the operator has accepted that inspection now
    // writes one telemetry line.
    if !command_metric_enabled(args, output_measurement_opted_in(), details.is_some())
        && !slow_read_records_metric(args, ended - started)
    {
        return;
    }
    let Some(label) = safe_command_surface(args) else {
        return;
    };
    // Spans never decide whether a line is written: a read-only command stays
    // telemetry-free however much of its work was timed.
    let mut details = with_spans(details.unwrap_or_default(), spans);
    if let Some(reason) = outcome_reason {
        details.entry("outcome_reason").or_insert(reason.into());
    }
    if let Some(cpu) = process_cpu_ms() {
        details.entry("cpu_ms").or_insert(cpu);
    }
    let Ok(cwd) = repository.map_or_else(std::env::current_dir, Ok) else {
        return;
    };
    let Ok(repo) = crate::GitRepo::discover(&cwd) else {
        return;
    };
    let Ok(main_root) = repo.main_root() else {
        return;
    };
    let session_id = session_id.or_else(|| {
        let store = crate::BrokerStore::open_current_in_repo(&main_root)
            .ok()
            .flatten()?;
        session_for_metric(args, &store, &repo)
    });
    if args.first().is_some_and(|command| command == "hook") && session_id.is_none() {
        return;
    }
    append_command_metric(
        &main_root,
        &label,
        duration_ms,
        exit,
        output_bytes,
        session_id,
        spans.attribution(started, ended),
        details,
    );
}

#[allow(clippy::too_many_arguments)]
fn append_command_metric(
    main_root: &std::path::Path,
    label: &str,
    duration_ms: i64,
    exit: u8,
    output_bytes: u64,
    session_id: Option<i64>,
    attribution: serde_json::Value,
    details: serde_json::Map<String, serde_json::Value>,
) {
    let line = command_metric_line(
        label,
        duration_ms,
        exit,
        output_bytes,
        session_id,
        attribution,
        details,
    );
    // Opt-in latency telemetry, not broker state: a command must never fail
    // or grow stderr noise because its own timing line could not be written.
    let Some(path) = command_metrics_path(main_root) else {
        return;
    };
    // Under the shared append lock, so a GC trim replacing this log can never
    // drop the row with the inode it replaces.
    crate::gc::metrics_trim::append_command_metric_line(main_root, &path, line.as_bytes());
}

/// Commands the router dispatches to the engine crate, which the broker
/// dispatcher never sees: `explore` and the symbol-graph groups.
const ENGINE_COMMANDS: &[&str] = &["explore", "graph", "task", "query", "facts", "analyze"];

/// Subcommand words an engine command label may carry. Safe by construction
/// like [`KNOWN_COMMAND_WORDS`]: an argument (a path, a symbol, task text)
/// can never reach the label.
const ENGINE_SUBCOMMAND_WORDS: &[&str] = &[
    "impact",
    "related",
    "status",
    "units",
    "materialize",
    "refresh",
    "node",
    "expand",
    "overview",
    "children",
    "parents",
    "callers",
    "callees",
    "docs",
    "configs",
    "pack",
    "context",
    "anchors",
    "scope",
    "next",
    "explain",
    "symbol",
    "deps",
    "public-functions",
    "function-usage",
    "full-json",
    "eval-json",
    "summary",
    "dead-code",
];

/// `explore`, or `graph.callers`: the label of an engine command.
fn engine_command_label(args: &[String]) -> Option<String> {
    let first = args.first()?.as_str();
    if !ENGINE_COMMANDS.contains(&first) {
        return None;
    }
    let second = args
        .get(1)
        .map(String::as_str)
        .filter(|word| first != "explore" && ENGINE_SUBCOMMAND_WORDS.contains(word));
    Some(match second {
        Some(second) => format!("{first}.{second}"),
        None => first.to_string(),
    })
}

/// `--repo <path>` when given, else the current directory.
fn engine_command_repository(args: &[String]) -> Option<std::path::PathBuf> {
    let value = args
        .windows(2)
        .find(|pair| pair[0] == "--repo")
        .map(|pair| std::path::PathBuf::from(&pair[1]))
        .or_else(|| {
            args.iter()
                .find_map(|arg| arg.strip_prefix("--repo="))
                .map(std::path::PathBuf::from)
        });
    value.or_else(|| std::env::current_dir().ok())
}

/// Run an engine-dispatched command (`explore`, `graph *`, `task *`, `query *`,
/// `facts *`, `analyze *`) and append its `command-metrics.jsonl` row.
///
/// These commands bypass the broker dispatcher, so until 2026-12-10 they
/// wrote no row at all: the commands agents call most were the ones with no
/// timing. The row carries the spans the engine opened on this thread
/// (`aethyme_engine::phase_spans`) beside any the broker recorded. It is
/// written only in a repository the broker has registered (its identity marker
/// in the git directory exists, which a repository cannot commit), so an
/// exploration of an unregistered checkout leaves no trace in it. Enrollment
/// reads that marker file alone: the broker database is never opened here. The
/// row's `engine_metric_enrollment` span times that decision.
/// `args` is the full argument list starting at the command word.
pub fn measure_engine_command(args: &[String], run: impl FnOnce() -> u8) -> u8 {
    let started = std::time::Instant::now();
    let spans = crate::phase_telemetry::Recorder::default();
    let code = {
        let _recording = crate::phase_telemetry::install(spans.clone());
        aethyme_engine::phase_spans::take().clear();
        let code = run();
        for (name, elapsed) in aethyme_engine::phase_spans::take() {
            crate::phase_telemetry::add(name, elapsed);
        }
        code
    };
    let ended = std::time::Instant::now();
    record_engine_command_metric(args, code, started, ended, &spans);
    code
}

fn record_engine_command_metric(
    args: &[String],
    exit: u8,
    started: std::time::Instant,
    ended: std::time::Instant,
    spans: &crate::phase_telemetry::Recorder,
) {
    let Some(label) = engine_command_label(args) else {
        return;
    };
    let _recording = crate::phase_telemetry::install(spans.clone());
    let enrollment = crate::phase_telemetry::span("engine_metric_enrollment");
    let Some(cwd) = engine_command_repository(args) else {
        return;
    };
    let Ok(repo) = crate::GitRepo::discover(&cwd) else {
        return;
    };
    let Ok(main_root) = repo.main_root() else {
        return;
    };
    // Gate on state a repository cannot commit: the broker's identity marker
    // in the git common directory. A committed `.aethyme` proves nothing.
    let registered = repo
        .git_common_dir()
        .ok()
        .and_then(|dir| crate::store::repository_identity::read_repository_uuid_marker(&dir).ok())
        .flatten()
        .is_some();
    drop(enrollment);
    if !registered {
        return;
    }
    let mut details = with_spans(serde_json::Map::new(), spans);
    if let Some(cpu) = process_cpu_ms() {
        details.insert("cpu_ms".into(), cpu);
    }
    if label == "explore" {
        let graph = if args.iter().any(|arg| arg == "--use-graph") {
            "experimental_graph"
        } else {
            "text_search"
        };
        details.insert("explore_mode".into(), graph.into());
    }
    // No session id: finding it opens the broker database, which these
    // hot-path commands do not pay for.
    let session_id = None;
    append_command_metric(
        &main_root,
        &label,
        (ended - started).as_millis() as i64,
        exit,
        0,
        session_id,
        spans.attribution(started, ended),
        details,
    );
}

/// `<main>/.aethyme/logs/command-metrics.jsonl`, its directory created.
pub(super) fn command_metrics_path(main_root: &std::path::Path) -> Option<std::path::PathBuf> {
    if !crate::gc::metrics_trim::metrics_directories_are_real(main_root) {
        return None;
    }
    let dir = main_root.join(".aethyme/logs");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir.join("command-metrics.jsonl"))
}

/// One command-metrics row, newline included. A row carrying `interrupted`
/// has the outcome `interrupted` whatever its exit status.
#[allow(clippy::too_many_arguments)]
pub(super) fn command_metric_line(
    label: &str,
    duration_ms: i64,
    exit: u8,
    output_bytes: u64,
    session_id: Option<i64>,
    attribution: serde_json::Value,
    mut details: serde_json::Map<String, serde_json::Value>,
) -> String {
    let mut attribution = attribution;
    let latency_attribution = attribution
        .as_object_mut()
        .and_then(|fields| fields.remove("latency_attribution"));
    if let Some(latency_attribution) = latency_attribution {
        details.insert("latency_attribution".into(), latency_attribution);
    }
    details.insert("session_id".into(), serde_json::json!(session_id));
    details.insert("attribution".into(), attribution);
    if let Some(key) = super::scorecard::recording_key() {
        details.insert("measurement_cohort".into(), key.into());
    }
    // A wrapped command chose its own exit code, so 3 is not a refusal here.
    let wrapped = details
        .get("outcome_reason")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|reason| {
            [
                crate::scoreboard::WRAPPED_COMMAND_FAILED,
                crate::scoreboard::WRAPPED_COMMAND_SIGNALLED,
            ]
            .contains(&reason)
        });
    let outcome = if details.contains_key("interrupted") {
        "interrupted"
    } else if wrapped {
        "failed"
    } else {
        match exit {
            crate::exit_status::SUCCESS => "succeeded",
            crate::exit_status::OUTCOME_UNKNOWN => "outcome_unknown",
            crate::exit_status::REFUSED => "refused",
            crate::exit_status::ENVIRONMENT => "environment_failure",
            _ => "failed",
        }
    };
    details.insert("outcome".into(), serde_json::json!(outcome));
    // Every refused, failed, environment_failure and outcome_unknown row says
    // why, by a code derived from a typed error or, failing that, the exit
    // class. An interrupted row carries its `interrupted` object instead.
    if !matches!(outcome, "succeeded" | "interrupted") {
        details
            .entry("outcome_reason")
            .or_insert(crate::exit_status::fallback_reason_for_exit(exit).into());
    }
    if aethyme_engine::phase_spans::coverage::enabled() {
        evidence::attach(&mut details);
        let terminal = match (label, exit) {
            (name, _) if name.starts_with("knowledge.") => match details
                .get("knowledge_request")
                .and_then(|v| v["status"].as_str())
            {
                Some("partial") if exit == 0 => "partial",
                Some("stale" | "denied" | "blocked" | "approval_required") => "refused",
                Some("cancelled") => "cancelled",
                Some("ok") if exit == 0 => "succeeded",
                _ => "failed",
            },
            ("leases.wait", crate::exit_status::LEASE_WAIT_TIMED_OUT) => "timeout",
            ("leases.wait", crate::exit_status::LEASE_WAIT_CANCELLED) => "cancelled",
            ("leases.wait", crate::exit_status::LEASE_WAIT_GRANTED) => "succeeded",
            ("leases.wait", crate::exit_status::LEASE_WAIT_DECLINED) => "refused",
            _ => outcome,
        };
        let report = aethyme_engine::phase_spans::coverage::command(
            label,
            terminal,
            duration_ms.max(0) as u64,
            &details,
        );
        // A hook or maintenance run is a separate process from the request observer.
        // Report its high-water mark, excluding child processes, only for this opt-in.
        if (matches!(label, "hook.SessionStart" | "hook.UserPromptSubmit")
            || details.contains_key("knowledge_maintenance"))
            && let Some(bytes) = knowledge::peak_rss()
        {
            details.insert("peak_rss_bytes".into(), serde_json::json!(bytes));
        }
        details.insert("knowledge_coverage".into(), report);
    }
    compact_row_fields(&mut details);
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let extra_fields = serde_json::to_string(&serde_json::Value::Object(details))
        .ok()
        .map(|json| json[1..json.len().saturating_sub(1)].to_string())
        .map(|fields| format!(",{fields}"))
        .unwrap_or_default();
    metric_line(ts, label, duration_ms, exit, output_bytes, &extra_fields)
}

/// Time between the plugin shim's start and this command's own clock: the
/// part of a hook the host waits for that no span can see. The shim names
/// itself; an inherited or mistaken value that is not the parent is ignored.
fn hook_shim_lead_ms(started: std::time::Instant) -> Option<u64> {
    let shim: i32 = std::env::var("AETHYME_HOOK_SHIM_PID").ok()?.parse().ok()?;
    #[cfg(unix)]
    if shim != std::os::unix::process::parent_id() as i32 {
        return None;
    }
    let began = crate::gates::process_started_at_ms(shim)?;
    let since_began = u64::try_from(crate::transcripts::now_ms().checked_sub(began)?).ok()?;
    since_began.checked_sub(started.elapsed().as_millis() as u64)
}

/// Record the actual hook transport result without changing its exit or stdout.
pub(crate) fn record_hook_metric(
    repo: Option<&str>,
    event: crate::agent_hook::HookEvent,
    started: std::time::Instant,
    output_bytes: u64,
    delivery: &'static str,
    spans: &crate::phase_telemetry::Recorder,
    resolved: Option<(std::path::PathBuf, i64)>,
) {
    let args = ["hook".into(), event.as_str().into()];
    if let Some((main, id)) = resolved
        && let Some(label) = safe_command_surface(&args)
    {
        let ended = std::time::Instant::now();
        let mut fields = with_spans(Default::default(), spans);
        fields.insert("hook_delivery".into(), delivery.into());
        fields.insert("hook_session_reused".into(), true.into());
        if let Some(lead) = hook_shim_lead_ms(started) {
            fields.insert("hook_shim_lead_ms".into(), lead.into());
        }
        if let Some(cpu) = process_cpu_ms() {
            fields.insert("cpu_ms".into(), cpu);
        }
        append_command_metric(
            &main,
            &label,
            (ended - started).as_millis() as i64,
            0,
            output_bytes,
            Some(id),
            spans.attribution(started, ended),
            fields,
        );
        return;
    }
    let cwd = repo.map_or_else(std::env::current_dir, |path| Ok(path.into()));
    if matches!(
        event,
        crate::agent_hook::HookEvent::PreToolUse | crate::agent_hook::HookEvent::PostToolUse
    ) && let Ok(cwd) = &cwd
        && let Some((main, _, session)) = crate::agent_hook::registered_hook_session(cwd)
        && let Some(label) = safe_command_surface(&args)
    {
        let ended = std::time::Instant::now();
        append_command_metric(
            &main,
            &label,
            (ended - started).as_millis() as i64,
            0,
            output_bytes,
            Some(session.id),
            spans.attribution(started, ended),
            with_spans(
                serde_json::Map::from_iter([("hook_delivery".into(), delivery.into())]),
                spans,
            ),
        );
        return;
    }
    let ended = std::time::Instant::now();
    if let Some(repo) = repo {
        set_metric_repository(std::path::Path::new(repo));
    }
    let mut details = serde_json::json!({ "hook_delivery": delivery });
    if let Some(lead) = hook_shim_lead_ms(started) {
        details["hook_shim_lead_ms"] = lead.into();
    }
    set_command_metric_details(details);
    record_command_metric(&args, 0, started, ended, output_bytes, spans);
}

/// CPU time this process and its reaped children used, in milliseconds:
/// `{"user", "system", "children_user", "children_system"}`. A command that
/// runs for minutes on a shared machine (the detached worker) shows here
/// whether it computed or waited.
#[cfg(unix)]
pub(super) fn process_cpu_ms() -> Option<serde_json::Value> {
    fn usage(who: libc::c_int) -> Option<(u64, u64)> {
        // SAFETY: `rusage` is plain data that `getrusage` fully initialises
        // on success; it is read only then.
        let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
        // SAFETY: a valid pointer to a local `rusage` and a valid `who`.
        if unsafe { libc::getrusage(who, &mut usage) } != 0 {
            return None;
        }
        let millis = |time: libc::timeval| {
            u64::try_from(time.tv_sec).unwrap_or(0) * 1_000
                + u64::try_from(time.tv_usec).unwrap_or(0) / 1_000
        };
        Some((millis(usage.ru_utime), millis(usage.ru_stime)))
    }
    let (user, system) = usage(libc::RUSAGE_SELF)?;
    let (children_user, children_system) = usage(libc::RUSAGE_CHILDREN).unwrap_or((0, 0));
    Some(serde_json::json!({
        "user": user,
        "system": system,
        "children_user": children_user,
        "children_system": children_system,
    }))
}

#[cfg(not(unix))]
pub(super) fn process_cpu_ms() -> Option<serde_json::Value> {
    None
}

/// Fold the spans recorded anywhere during the command into its metric
/// fields. A phase or count the command named itself wins over a span of the
/// same name; `phase_counts` says how many times each span ran, beside any
/// counts the command attached.
pub(super) fn with_spans(
    mut fields: serde_json::Map<String, serde_json::Value>,
    spans: &crate::phase_telemetry::Recorder,
) -> serde_json::Map<String, serde_json::Value> {
    // Attached facts (a lock's queue position, who held it) are top-level
    // fields; one the command attached itself under the same name wins.
    for (name, value) in spans.attachments() {
        fields.entry(name).or_insert(value);
    }
    if aethyme_engine::phase_spans::coverage::enabled() {
        let mut micros = spans.totals_micros();
        micros.retain(|name, _| {
            name.starts_with("knowledge_")
                || name.starts_with("store_")
                || name == "broker_open"
                || name == "hook_dispatch"
        });
        if !micros.is_empty() {
            fields.insert("knowledge_phase_us".into(), serde_json::json!(micros));
        }
    }
    let (millis, counts) = spans.totals();
    if millis.is_empty() {
        return fields;
    }
    let phases = object_field(&mut fields, "phase_timings_ms");
    for (name, elapsed) in millis {
        phases.entry(name).or_insert(elapsed.into());
    }
    let named = object_field(&mut fields, "phase_counts");
    for (name, count) in counts {
        named.entry(name).or_insert(count.into());
    }
    fields
}

/// Drop what a reader can recompute, so a row carries only information.
/// Absent means the same as the dropped value, and no key is renamed:
///
/// - a `phase_timings_ms` entry of 0 is dropped (a span that ran in under a
///   millisecond keeps its `phase_counts` entry, which says it ran);
/// - a `phase_counts` entry of 0 is dropped, and so is one of 1 whose name
///   still has a `phase_timings_ms` entry (a timed span ran once);
/// - null fields and empty objects or arrays are dropped, at any depth.
///
/// Readers therefore take a missing timing as 0, and a missing count as 1
/// when the name has a timing and 0 when it has none.
pub(super) fn compact_row_fields(fields: &mut serde_json::Map<String, serde_json::Value>) {
    if let Some(serde_json::Value::Object(timings)) = fields.get_mut("phase_timings_ms") {
        timings.retain(|_, value| value.as_u64() != Some(0));
    }
    let timed: std::collections::BTreeSet<String> = match fields.get("phase_timings_ms") {
        Some(serde_json::Value::Object(timings)) => timings.keys().cloned().collect(),
        _ => Default::default(),
    };
    if let Some(serde_json::Value::Object(counts)) = fields.get_mut("phase_counts") {
        counts.retain(|name, value| match value.as_u64() {
            Some(0) => false,
            Some(1) => !timed.contains(name),
            _ => true,
        });
    }
    prune_empty(fields);
}

fn prune_empty(fields: &mut serde_json::Map<String, serde_json::Value>) {
    for value in fields.values_mut() {
        if let serde_json::Value::Object(inner) = value {
            prune_empty(inner);
        }
    }
    fields.retain(|_, value| match value {
        serde_json::Value::Null => false,
        serde_json::Value::Object(inner) => !inner.is_empty(),
        serde_json::Value::Array(items) => !items.is_empty(),
        _ => true,
    });
}

/// The object at `key`, created when absent. Every reader of these rows
/// expects an object there, so a command that attached anything else is a
/// bug: the value is replaced (and the spans recorded) rather than the spans
/// being dropped without a trace.
fn object_field<'a>(
    fields: &'a mut serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> &'a mut serde_json::Map<String, serde_json::Value> {
    let value = fields
        .entry(key)
        .or_insert_with(|| serde_json::Value::Object(Default::default()));
    if !value.is_object() {
        *value = serde_json::Value::Object(Default::default());
    }
    match value {
        serde_json::Value::Object(object) => object,
        _ => unreachable!("replaced by an object above"),
    }
}

/// Whether this invocation should contribute command-latency telemetry.
/// Report-only commands stay telemetry-free; variants that mutate broker,
/// repository, or installation state remain observable.
/// Whether the operator opted into measuring read-only command output.
///
/// Off by default so inspection stays side-effect free. `AETHYME_MEASURE_OUTPUT`
/// is read per invocation rather than cached, so enabling it needs no restart of
/// anything and a wrapper can scope it to a single command.
pub(crate) fn output_measurement_opted_in() -> bool {
    std::env::var_os("AETHYME_MEASURE_OUTPUT")
        .map(|value| {
            let value = value.to_string_lossy().to_ascii_lowercase();
            !matches!(value.as_str(), "" | "0" | "false" | "no" | "off")
        })
        .unwrap_or(false)
}

pub(super) fn command_records_metric(args: &[String]) -> bool {
    if super::routine_status(args) {
        return false;
    }
    match args.first().map(String::as_str) {
        // Quick-test owns a temporary repository that is removed before the
        // dispatcher records telemetry; there is no durable repository target.
        Some("quick-test") => false,
        // `insights` reads the same history `metrics` accounts for. Polling it
        // from cron must not write a telemetry line, or the report would be one
        // of the things it reports on.
        Some(
            "certify" | "readiness" | "queue" | "metrics" | "insights" | "handoff" | "exec-status"
            | "worktree-root" | "worktrees" | "owners",
        ) => false,
        Some("advisories") => matches!(args.get(1).map(String::as_str), Some("ack" | "suppress")),
        Some("exposures") => args.get(1).map(String::as_str) == Some("apply"),
        // A plan stays telemetry-free like every other read view.
        Some("main-checkout") => args.iter().any(|arg| arg == "--apply"),
        // A status read stays quiet; a build is the lane, and its own row is
        // how the build's time is attributed (see cross-process-consumers.md).
        Some("main-graph") => args.get(1).map(String::as_str) != Some("status"),
        // Every proof verb records its row: plan, check and stats are cheap,
        // and the row is how the lane's own cost is measured.
        Some("proof") => true,
        Some("report") => args.get(1).map(String::as_str) == Some("file"),
        Some("quality-report") => args.get(1).map(String::as_str) != Some("plan"),
        Some("issues" | "outcomes") => true,
        // Read views stay side-effect free, and background watch polls stay
        // quiet unless an operator opts into detailed measurement.
        Some("watch") => match args.get(2).map(String::as_str) {
            Some("start" | "pause" | "resume" | "stop" | "ack") => true,
            Some("monitoring" | "service") => {
                matches!(
                    args.get(3).map(String::as_str),
                    Some("activate" | "deactivate" | "install")
                )
            }
            _ => false,
        },
        Some("external-events") => matches!(
            args.get(1).map(String::as_str),
            Some("ingest" | "reconcile")
        ),
        Some("review") => !matches!(args.get(1).map(String::as_str), Some("show")),
        Some("checkpoint") => args.get(1).map(String::as_str) == Some("apply"),
        // The detached artifact worker writes one phase-timing line per run,
        // so its removal slices leave timing evidence.
        // The trash catch-up lane process and the operator's `gc trash
        // drain` record their lane (`checkout_trash_catchup`) and drains.
        Some("gc") => match args.get(1).map(String::as_str) {
            Some(
                "apply" | "sweep" | "__continue-artifacts" | "__trash-catchup" | "__retire-lane",
            ) => true,
            Some("trash") => args.get(2).map(String::as_str) == Some("drain"),
            _ => false,
        },
        // A reclaim plan is an observation and writes no outcome event; it
        // records its timing line by attaching phase details once it has run,
        // so a refused selector still leaves no telemetry behind. An apply
        // removes directories, so like `gc apply` it writes an outcome event
        // and a `reclaim.apply` row on every run, refusals included; once it
        // has scanned, the row carries its phase timings and counts.
        Some("reclaim") => args.get(1).map(String::as_str) == Some("apply"),
        Some("storage") => match args.get(1).map(String::as_str) {
            Some("apply") => true,
            Some("attribute") => args.iter().any(|arg| arg == "--apply"),
            Some("identity") => args.get(2).map(String::as_str) == Some("apply"),
            _ => false,
        },
        Some("representation") => args.get(1).map(String::as_str) == Some("record"),
        Some("operations") => args.get(1).map(String::as_str) == Some("reconcile"),
        Some("merge-chain") => !args.iter().any(|arg| arg == "--dry-run"),
        Some("git" | "gh") => {
            let command = args
                .iter()
                .position(|arg| arg == "--")
                .map(|index| &args[index + 1..])
                .unwrap_or(&[]);
            let effect = if args.first().map(String::as_str) == Some("git") {
                crate::classify_git(command)
            } else {
                crate::classify_gh(command)
            };
            effect != Some(crate::OperationEffect::Read)
        }
        Some("hooks") => !matches!(args.get(1).map(String::as_str), Some("status" | "snippet")),
        Some("leases") => !matches!(
            args.get(1).map(String::as_str),
            Some("plan" | "export" | "explain")
        ),
        Some("ownership") => matches!(args.get(1).map(String::as_str), Some("claim" | "release")),
        Some("console") => args.get(1).map(String::as_str) == Some("run"),
        Some("resources") => !matches!(
            args.get(1).map(String::as_str),
            Some("plan" | "explain" | "list")
        ),
        Some("events") => args.get(1).map(String::as_str) == Some("prune"),
        Some("gates") => match args.get(1).map(String::as_str) {
            Some("affected") => true,
            Some("validate" | "manifest" | "scope" | "semantic") => false,
            Some("doctor") => args.iter().any(|arg| arg == "--probe"),
            _ => true,
        },
        Some("doctor") => {
            args.get(1).map(String::as_str) == Some("apply")
                || args.iter().any(|arg| arg == "--fix-version")
        }
        Some("trust") => args.get(1).map(String::as_str) != Some("status"),
        Some("blockers") => false,
        // Listing the outbox is a read; claims, dispatches and completions
        // change it.
        Some("deliveries") => args.get(1).map(String::as_str) != Some("list"),
        // A push plan reads the remote and changes nothing.
        Some("push") => !args.iter().any(|arg| arg == "--plan"),
        _ => true,
    }
}

/// Decide whether this invocation writes a timing line. A GC plan is a
/// special case: its candidate set may rewrite this same metrics file, so
/// recording the plan afterward would invalidate the digest it just produced.
pub(super) fn command_metric_enabled(args: &[String], opted_in: bool, has_details: bool) -> bool {
    // Explicit output measurement cannot make this temporary smoke command
    // write telemetry into the unrelated repository that invoked it.
    if args.first().map(String::as_str) == Some("quick-test") {
        return false;
    }
    if matches!(
        (
            args.first().map(String::as_str),
            args.get(1).map(String::as_str)
        ),
        (Some("gc"), Some("plan"))
    ) {
        return false;
    }
    // Every `status` call appends its row, routine compact status included:
    // identifying who polls status, and in which form, is what the row is
    // for. It is a log append, so routine status still writes no broker
    // state and no outcome event (`command_records_outcome` stays false).
    command_records_metric(args)
        || opted_in
        || has_details
        || args.first().map(String::as_str) == Some("status")
}

/// From this long, an `operations` read view writes its timing line.
const SLOW_READ_METRIC_FLOOR: std::time::Duration = std::time::Duration::from_secs(1);

/// A slow `operations` read records its row although a fast one stays quiet.
///
/// `operations list --session N --provider git` read 1 GB of history per call
/// on the busiest repository and left no trace, so its cost was found only by
/// sampling live processes. The row is a log append: no broker state, no
/// outcome event. `--read-only-snapshot` still writes nothing at all.
fn slow_read_records_metric(args: &[String], elapsed: std::time::Duration) -> bool {
    elapsed >= SLOW_READ_METRIC_FLOOR
        && args.first().map(String::as_str) == Some("operations")
        && !args.iter().any(|arg| arg == "--read-only-snapshot")
}

/// `gates affected` opts into a timing line while preserving its read-only
/// event-store contract. Other outcome events follow the command metric policy.
fn command_records_outcome(args: &[String]) -> bool {
    !matches!(
        (
            args.first().map(String::as_str),
            args.get(1).map(String::as_str)
        ),
        (Some("gates"), Some("affected"))
            | (
                Some("gc"),
                Some("__continue-artifacts" | "__trash-catchup" | "__retire-lane")
            )
    ) && command_records_metric(args)
}

/// One `command-metrics.jsonl` row.
///
/// `aethyme_version` is what makes two releases comparable: impact is measured
/// by deploying a release and reading the rows it wrote, and a row that does
/// not say which binary produced it can only be attributed by guessing from
/// its timestamp. `extra_fields` is either empty or begins with a comma.
fn metric_line(
    ts: i64,
    label: &str,
    duration_ms: i64,
    exit: u8,
    output_bytes: u64,
    extra_fields: &str,
) -> String {
    format!(
        "{{\"ts\":{ts},\"aethyme_version\":\"{}\",\"command\":\"{label}\",\"duration_ms\":{duration_ms},\"exit\":{exit},\"output_bytes\":{output_bytes}{extra_fields}}}\n",
        env!("CARGO_PKG_VERSION")
    )
}

#[cfg(test)]
mod tests {
    fn engine_label(command: &str) -> Option<String> {
        engine_command_label(&command.split(' ').map(str::to_string).collect::<Vec<_>>())
    }

    #[test]
    fn the_repo_flag_is_read_in_both_spellings() {
        let spaced = ["explore", "--repo", "/a/b"].map(str::to_string);
        let joined = ["graph", "node", "--repo=/a/c"].map(str::to_string);
        assert_eq!(
            engine_command_repository(&spaced).unwrap().to_str(),
            Some("/a/b")
        );
        assert_eq!(
            engine_command_repository(&joined).unwrap().to_str(),
            Some("/a/c")
        );
        assert_eq!(
            engine_label("graph related --files a").as_deref(),
            Some("graph.related")
        );
    }

    #[test]
    fn engine_commands_get_labels_without_arguments() {
        assert_eq!(
            engine_label("explore --request secret-task").as_deref(),
            Some("explore")
        );
        assert_eq!(
            engine_label("graph callers /repo Secret").as_deref(),
            Some("graph.callers")
        );
        assert_eq!(
            engine_label("graph impact --repo /r").as_deref(),
            Some("graph.impact")
        );
        assert_eq!(
            engine_label("task scope --task x").as_deref(),
            Some("task.scope")
        );
        // A positional that is not a known subcommand word never reaches the label.
        assert_eq!(
            engine_label("query /private/path").as_deref(),
            Some("query")
        );
        assert_eq!(engine_label("status"), None);
    }

    #[test]
    fn an_engine_command_writes_a_row_with_its_spans_only_in_a_registered_repository() {
        let root = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            assert!(
                std::process::Command::new("git")
                    .args(args)
                    .current_dir(root.path())
                    .status()
                    .unwrap()
                    .success()
            );
        };
        git(&["init", "-q", "-b", "main"]);
        let args: Vec<String> = ["explore", "--request", "x", "--repo"]
            .into_iter()
            .map(str::to_string)
            .chain([root.path().to_str().unwrap().to_string()])
            .collect();
        let log = root.path().join(".aethyme/logs/command-metrics.jsonl");

        // Unenrolled: no `.aethyme` directory, so no trace is created.
        assert_eq!(measure_engine_command(&args, || 0), 0);
        assert!(!root.path().join(".aethyme").exists());

        std::fs::create_dir(root.path().join(".aethyme")).unwrap();
        // A committed `.aethyme` is not enrollment: the broker's identity
        // marker in the git directory, which a repository cannot ship, is.
        assert_eq!(measure_engine_command(&args, || 0), 0);
        assert!(!log.exists());
        crate::store::repository_identity::ensure_repository_uuid_marker(
            &root.path().join(".git"),
            None,
        )
        .unwrap();
        let code = measure_engine_command(&args, || {
            drop(aethyme_engine::phase_spans::span("explore_source_search"));
            3
        });
        assert_eq!(code, 3);
        let text = std::fs::read_to_string(&log).unwrap();
        let row: serde_json::Value = serde_json::from_str(text.lines().last().unwrap()).unwrap();
        assert_eq!(row["command"], "explore");
        assert_eq!(row["exit"], 3);
        assert_eq!(row["explore_mode"], "text_search");
        assert!(
            row["phase_counts"]["explore_source_search"] == 1
                || row["phase_timings_ms"]["explore_source_search"].is_u64(),
            "{row}"
        );
        assert!(!text.contains("secret"));
    }

    use super::{
        SLOW_READ_METRIC_FLOOR, command_metric_enabled, command_records_metric,
        command_records_outcome, engine_command_label, engine_command_repository,
        measure_engine_command, metric_line, safe_command_surface, slow_read_records_metric,
        with_spans,
    };

    #[test]
    fn command_metric_line_promotes_latency_and_preserves_legacy_fields() {
        let latency = serde_json::json!({
            "schema_version": 1,
            "elapsed_ms": 10,
            "exclusive_wall_ms": {"unknown": 10},
        });
        let line = super::command_metric_line(
            "status",
            10,
            crate::exit_status::SUCCESS,
            0,
            None,
            serde_json::json!({
                "schema_version": 1,
                "child_command_ms": 0,
                "queue_wait_ms": 0,
                "broker_and_unattributed_ms": 10,
                "retries": 0,
                "latency_attribution": latency,
            }),
            serde_json::Map::new(),
        );
        let row: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(row["command"], "status");
        assert_eq!(row["duration_ms"], 10);
        assert_eq!(row["exit"], crate::exit_status::SUCCESS);
        assert!(row["ts"].is_i64());
        assert!(row["aethyme_version"].is_string());
        assert_eq!(row["latency_attribution"]["elapsed_ms"], 10);
        assert_eq!(row["attribution"]["schema_version"], 1);
        assert!(row["attribution"].get("latency_attribution").is_none());
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn knowledge_peak_memory_uses_byte_units() {
        assert!(super::knowledge::peak_rss().is_some_and(|bytes| bytes >= 1024 * 1024));
    }

    #[cfg(unix)]
    #[test]
    fn metric_lines_carry_the_process_cpu_time() {
        let cpu = super::process_cpu_ms().expect("getrusage works on unix");
        for field in ["user", "system", "children_user", "children_system"] {
            assert!(cpu[field].is_u64(), "{field}: {cpu}");
        }
    }

    #[test]
    fn caller_hints_keep_only_the_executable_name() {
        use super::sanitize_process_name;
        assert_eq!(sanitize_process_name("zsh\n").as_deref(), Some("zsh"));
        assert_eq!(
            sanitize_process_name("/usr/local/bin/node").as_deref(),
            Some("node")
        );
        assert_eq!(sanitize_process_name("-zsh").as_deref(), Some("zsh"));
        assert_eq!(
            sanitize_process_name("/opt/My Tools/poll er").as_deref(),
            Some("poller")
        );
        assert_eq!(sanitize_process_name("  \n"), None);
        assert_eq!(sanitize_process_name(&"x".repeat(200)).unwrap().len(), 64);
    }

    #[test]
    fn this_process_reports_a_bare_parent_name() {
        if let Some(name) = super::caller_hint() {
            assert!(!name.is_empty() && name.len() <= 64);
            assert!(!name.contains('/') && !name.contains(' '));
        }
    }

    #[test]
    fn every_metric_row_names_the_release_that_wrote_it() {
        let line = metric_line(
            7,
            "submit",
            1200,
            3,
            42,
            ",\"phase_counts\":{\"broker_open\":1}",
        );
        assert!(line.ends_with('\n'));
        let row: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(row["aethyme_version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(row["ts"], 7);
        assert_eq!(row["command"], "submit");
        assert_eq!(row["duration_ms"], 1200);
        assert_eq!(row["exit"], 3);
        assert_eq!(row["output_bytes"], 42);
        assert_eq!(row["phase_counts"]["broker_open"], 1);

        let bare: serde_json::Value =
            serde_json::from_str(&metric_line(7, "status", 1, 0, 0, "")).unwrap();
        assert_eq!(bare["aethyme_version"], env!("CARGO_PKG_VERSION"));
    }

    /// Labels are built from the resolved internal spelling, which is what
    /// the dispatcher records.
    fn label(public: &str) -> Option<String> {
        let args = public
            .split_whitespace()
            .map(str::to_string)
            .collect::<Vec<_>>();
        safe_command_surface(&super::super::surface::resolve(&args).args)
    }

    #[test]
    fn the_three_ways_to_end_a_session_record_distinct_labels() {
        assert_eq!(label("finish --session 3").as_deref(), Some("finish"));
        assert_eq!(label("finish close --session 3").as_deref(), Some("close"));
        assert_eq!(label("finish cleanup 3").as_deref(), Some("cleanup"));
        // The pre-six-verb spelling is the same command, so the same label.
        assert_eq!(label("close --session 3").as_deref(), Some("close"));
    }

    #[test]
    fn resolved_public_and_advanced_verbs_have_command_labels() {
        use super::super::surface::{ADVANCED_VERBS, PUBLIC_VERBS, public_forms};
        for &(verb, _) in PUBLIC_VERBS {
            assert!(label(verb).is_some(), "{verb}");
        }
        for &(verb, _) in ADVANCED_VERBS {
            assert!(label(&format!("advanced {verb}")).is_some(), "{verb}");
        }
        for (verb, form) in public_forms() {
            assert!(label(&format!("{verb} {form}")).is_some(), "{verb} {form}");
        }
    }

    #[test]
    fn newly_labelled_inspections_and_polls_stay_quiet_by_default() {
        for invocation in [
            &["worktrees", "--measure"][..],
            &["watch", "pr", "list"],
            &["watch", "pr", "monitoring", "status"],
            &["watch", "pr", "service", "plan"],
            &["watch", "pr", "poll"],
            &["watch", "pr", "tick"],
            &["watch", "repo", "events"],
        ] {
            let args: Vec<_> = invocation.iter().map(|word| (*word).to_owned()).collect();
            assert!(safe_command_surface(&args).is_some(), "{invocation:?}");
            assert!(
                !command_metric_enabled(&args, false, false),
                "{invocation:?}"
            );
            assert!(command_metric_enabled(&args, true, false), "{invocation:?}");
            assert!(!command_records_outcome(&args), "{invocation:?}");
        }
    }

    #[test]
    fn only_a_slow_operations_read_records_its_row() {
        let args = |words: &[&str]| -> Vec<String> {
            words.iter().map(|word| (*word).to_owned()).collect()
        };
        let list = args(&["operations", "list", "--provider", "git"]);
        let slow = SLOW_READ_METRIC_FLOOR;
        assert!(slow_read_records_metric(&list, slow));
        assert!(!command_records_outcome(&list));
        assert_eq!(
            safe_command_surface(&list).as_deref(),
            Some("operations.list")
        );
        assert!(!slow_read_records_metric(&list, slow / 2));
        let snapshot = args(&["operations", "list", "--read-only-snapshot"]);
        assert!(!slow_read_records_metric(&snapshot, slow));
        assert!(!slow_read_records_metric(&args(&["insights"]), slow));
    }

    #[test]
    fn positional_values_never_reach_a_label() {
        assert_eq!(
            label("finish close --session 3 --json").as_deref(),
            Some("close")
        );
        assert_eq!(
            label("finish cleanup 42 --force").as_deref(),
            Some("cleanup")
        );
    }

    #[test]
    fn affected_gates_records_phase_metrics_without_a_broker_outcome_event() {
        let affected = ["gates", "affected", "--session", "7"]
            .into_iter()
            .map(str::to_string)
            .collect::<Vec<_>>();
        assert!(command_records_metric(&affected));
        assert!(!command_records_outcome(&affected));

        let run = ["gates", "run", "--session", "7"]
            .into_iter()
            .map(str::to_string)
            .collect::<Vec<_>>();
        assert!(command_records_outcome(&run));
    }

    /// The detached artifact worker leaves a timing line per run (its removal
    /// slices were otherwise invisible) but no broker outcome event, which
    /// would add a database row every minute.
    #[test]
    fn the_artifact_worker_records_phase_metrics_without_an_outcome_event() {
        let worker = ["gc", "__continue-artifacts", "/repository"].map(str::to_string);
        assert!(command_records_metric(&worker));
        assert!(!command_records_outcome(&worker));
        assert_eq!(
            safe_command_surface(&worker).as_deref(),
            Some("gc.__continue-artifacts")
        );
        let sweep = ["gc", "sweep", "--json"].map(str::to_string);
        assert_eq!(safe_command_surface(&sweep).as_deref(), Some("gc.sweep"));
    }

    /// The trash catch-up lane process writes its own row (labelled, no
    /// outcome event, like the worker), and so does `gc trash drain`.
    #[test]
    fn the_trash_catchup_lane_and_gc_trash_drain_write_metric_rows() {
        let lane = ["gc", "__trash-catchup", "/repository"].map(str::to_string);
        assert!(command_records_metric(&lane));
        assert!(!command_records_outcome(&lane));
        assert_eq!(
            safe_command_surface(&lane).as_deref(),
            Some("gc.__trash-catchup")
        );
        let drain = ["gc", "trash", "drain", "--json"].map(str::to_string);
        assert!(command_records_metric(&drain));
        assert_eq!(safe_command_surface(&drain).as_deref(), Some("gc.trash"));
        let other = ["gc", "trash", "list"].map(str::to_string);
        assert!(!command_records_metric(&other));
    }

    /// The checkout retirement lane process writes its own row (labelled,
    /// no outcome event, like the trash catch-up lane).
    #[test]
    fn the_checkout_retirement_lane_writes_a_metric_row() {
        let lane = ["gc", "__retire-lane", "/repository"].map(str::to_string);
        assert!(command_records_metric(&lane));
        assert!(!command_records_outcome(&lane));
        assert_eq!(
            safe_command_surface(&lane).as_deref(),
            Some("gc.__retire-lane")
        );
    }

    #[test]
    fn a_push_plan_is_an_observation_and_a_push_is_not() {
        let plan = ["push", "--session", "7", "--plan"].map(str::to_string);
        assert!(!command_records_metric(&plan));
        assert!(!command_records_outcome(&plan));
        let push = ["push", "--session", "7"].map(str::to_string);
        assert!(command_records_metric(&push));
    }

    #[test]
    fn compact_status_is_routine_and_full_status_is_recorded() {
        let compact = ["status", "--json"].map(str::to_string);
        assert!(!command_records_metric(&compact));
        assert!(!command_records_outcome(&compact));
        assert!(command_metric_enabled(&compact, false, false));
        let focused = ["status", "--session", "7", "--json"].map(str::to_string);
        assert!(command_metric_enabled(&focused, false, false));
        let full = ["status", "--full", "--json"].map(str::to_string);
        assert!(command_records_metric(&full));
    }

    #[test]
    fn exec_status_is_read_only_but_can_be_measured_when_opted_in() {
        let args = ["exec-status", "--session", "7"].map(str::to_string);
        assert_eq!(safe_command_surface(&args).as_deref(), Some("exec-status"));
        assert!(!command_records_metric(&args));
        assert!(!command_records_outcome(&args));
        assert!(command_metric_enabled(&args, true, false));
    }

    #[test]
    fn quick_test_does_not_write_invoking_repository_telemetry() {
        let quick_test = ["quick-test"].map(str::to_string);
        assert!(!command_records_metric(&quick_test));
        assert!(!command_records_outcome(&quick_test));
        assert!(!command_metric_enabled(&quick_test, true, true));
    }

    /// A whole-root reclaim plan ran for minutes and left no row at all: its
    /// label was unknown. It now records once it has run, and only then.
    #[test]
    fn a_reclaim_plan_records_its_metric_only_through_attached_details() {
        let plan = ["reclaim", "plan", "--json"].map(str::to_string);
        assert_eq!(label("gc reclaim plan").as_deref(), Some("reclaim.plan"));
        assert!(!command_records_metric(&plan));
        assert!(!command_records_outcome(&plan));
        assert!(
            !command_metric_enabled(&plan, false, false),
            "a refused selector attaches nothing and writes nothing"
        );
        assert!(command_metric_enabled(&plan, false, true));
    }

    /// Apply removes directories and used to leave neither a row nor an
    /// outcome event: `reclaim` was excluded wholesale with the plan.
    #[test]
    fn a_reclaim_apply_records_its_metric_and_outcome() {
        let digest = "a".repeat(64);
        let apply = ["reclaim", "apply", "--confirm", digest.as_str()].map(str::to_string);
        assert_eq!(
            label(&format!("gc reclaim apply --confirm {digest}")).as_deref(),
            Some("reclaim.apply")
        );
        assert!(command_records_metric(&apply));
        assert!(command_records_outcome(&apply));
        assert!(command_metric_enabled(&apply, false, false));
    }

    /// A command that attaches a malformed `phase_counts` must not make the
    /// spans vanish without a trace.
    #[test]
    fn spans_survive_a_non_object_phase_field() {
        let spans = crate::phase_telemetry::Recorder::default();
        {
            let _installed = crate::phase_telemetry::install(spans.clone());
            crate::phase_telemetry::add("subprocess_git", std::time::Duration::from_millis(2));
        }
        let attached = serde_json::json!({"phase_timings_ms": 7, "phase_counts": [1, 2]});

        let fields = with_spans(attached.as_object().unwrap().clone(), &spans);

        assert_eq!(fields["phase_counts"]["subprocess_git"], 1);
        assert_eq!(fields["phase_timings_ms"]["subprocess_git"], 2);
    }

    #[test]
    fn spans_never_replace_counts_or_phases_the_command_attached() {
        let spans = crate::phase_telemetry::Recorder::default();
        {
            let _installed = crate::phase_telemetry::install(spans.clone());
            crate::phase_telemetry::add("subprocess_git", std::time::Duration::from_millis(2));
            crate::phase_telemetry::add("measured", std::time::Duration::from_millis(9));
        }
        let attached = serde_json::json!({
            "phase_timings_ms": {"measured": 1},
            "phase_counts": {"measured": 40, "unmeasured": 3},
        });

        let fields = with_spans(attached.as_object().unwrap().clone(), &spans);

        assert_eq!(fields["phase_counts"]["measured"], 40);
        assert_eq!(fields["phase_counts"]["unmeasured"], 3);
        assert_eq!(fields["phase_counts"]["subprocess_git"], 1);
        assert_eq!(fields["phase_timings_ms"]["measured"], 1);
        assert_eq!(fields["phase_timings_ms"]["subprocess_git"], 2);
    }

    #[test]
    fn attached_facts_reach_the_metric_line_without_replacing_the_commands_own() {
        let spans = crate::phase_telemetry::Recorder::default();
        {
            let _installed = crate::phase_telemetry::install(spans.clone());
            crate::phase_telemetry::attach(
                "lifecycle_lock",
                serde_json::json!({"queue_position": 2, "outcome": "timeout"}),
            );
            crate::phase_telemetry::attach("owned", serde_json::json!("from a span"));
        }
        let attached = serde_json::json!({"owned": "by the command"});

        let fields = with_spans(attached.as_object().unwrap().clone(), &spans);

        assert_eq!(fields["lifecycle_lock"]["queue_position"], 2);
        assert_eq!(fields["lifecycle_lock"]["outcome"], "timeout");
        assert_eq!(fields["owned"], "by the command");
    }

    #[test]
    fn opted_in_measurement_does_not_make_gc_plan_rewrite_its_own_input() {
        let gc_plan = ["gc", "plan"].map(str::to_string);
        assert!(!command_metric_enabled(&gc_plan, true, false));
        assert!(!command_metric_enabled(&gc_plan, true, true));

        let status = ["status"].map(str::to_string);
        assert!(command_metric_enabled(&status, true, false));

        let gc_apply = ["gc", "apply"].map(str::to_string);
        assert!(command_metric_enabled(&gc_apply, false, false));
    }

    /// Real row shapes (an `exec`, a `status`, a `prepare` and a `gc`; paths,
    /// ids and hashes replaced by placeholders), as written before compaction.
    const REPRESENTATIVE_ROWS: &str = include_str!("telemetry_fixtures/representative_rows.jsonl");

    fn effective(
        row: &serde_json::Map<String, serde_json::Value>,
    ) -> std::collections::BTreeMap<String, (u64, u64)> {
        let get = |field: &str| {
            row.get(field)
                .and_then(|value| value.as_object())
                .cloned()
                .unwrap_or_default()
        };
        let (timings, counts) = (get("phase_timings_ms"), get("phase_counts"));
        let mut names: std::collections::BTreeSet<&String> = timings.keys().collect();
        names.extend(counts.keys());
        names
            .into_iter()
            .map(|name| {
                let ms = timings.get(name).and_then(|v| v.as_u64()).unwrap_or(0);
                // Absent count: 1 when the name has a timing, else 0.
                let count = counts
                    .get(name)
                    .and_then(|v| v.as_u64())
                    .unwrap_or(u64::from(timings.contains_key(name)));
                (name.clone(), (ms, count))
            })
            .filter(|(_, (ms, count))| *ms != 0 || *count != 0)
            .collect()
    }

    #[test]
    fn compaction_keeps_every_phase_fact_and_shrinks_representative_rows() {
        let (mut before_total, mut after_total) = (0usize, 0usize);
        for line in REPRESENTATIVE_ROWS.lines() {
            let original: serde_json::Map<String, serde_json::Value> =
                serde_json::from_str(line).unwrap();
            let mut compacted = original.clone();
            super::compact_row_fields(&mut compacted);

            // Same timings and counts once absent is read as 0 (or 1 beside a timing).
            assert_eq!(effective(&compacted), effective(&original), "{line}");
            // Nothing a reader branches on moved.
            for field in ["ts", "command", "duration_ms", "exit", "outcome", "cpu_ms"] {
                assert_eq!(compacted.get(field), original.get(field), "{field}");
            }
            let json = serde_json::Value::Object(compacted.clone());
            assert!(!json.to_string().contains("null"), "{json}");
            assert!(!json.to_string().contains("{}") && !json.to_string().contains("[]"));

            let before = line.len();
            let after = serde_json::to_string(&compacted).unwrap().len();
            assert!(after * 100 <= before * 90, "{before} -> {after}: {line}");
            before_total += before;
            after_total += after;
        }
        eprintln!("representative rows: {before_total} -> {after_total} bytes");
        // Measured at 38438 -> about 26900: the entries that only said
        // "zero" or "once" are gone, and counters that ran once without a
        // measurable time stay as the only record that they ran.
        assert!(
            after_total * 100 <= before_total * 75,
            "{before_total} -> {after_total}"
        );
    }

    #[test]
    fn compaction_drops_zero_and_implied_entries_only() {
        let mut fields = serde_json::json!({
            "session_id": null,
            "empty": {},
            "list": [],
            "nested": {"keep": 0, "gone": null, "also_gone": {}},
            "phase_timings_ms": {"timed_once": 7, "timed_twice": 9, "zero_once": 0, "zero_never": 0},
            "phase_counts": {"timed_once": 1, "timed_twice": 2, "zero_once": 1, "zero_never": 0, "plain": 3},
        })
        .as_object()
        .unwrap()
        .clone();
        super::compact_row_fields(&mut fields);
        assert_eq!(
            serde_json::Value::Object(fields),
            serde_json::json!({
                "nested": {"keep": 0},
                "phase_timings_ms": {"timed_once": 7, "timed_twice": 9},
                "phase_counts": {"timed_twice": 2, "zero_once": 1, "plain": 3},
            })
        );
    }
}
