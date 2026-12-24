//! Metrics of the commands the engine runs.

use super::*;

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
pub(super) fn engine_command_label(args: &[String]) -> Option<String> {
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
pub(super) fn engine_command_repository(args: &[String]) -> Option<std::path::PathBuf> {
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
