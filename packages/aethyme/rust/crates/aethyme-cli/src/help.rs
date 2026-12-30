//! `--help` for every top-level command, answered by the router before any
//! command runs (Phase 4, P4.3).
//!
//! Several groups used to treat `--help` as an ordinary argument: `graph`,
//! `enhance`, `task` and friends errored, and `graph materialize --help`
//! defaulted `--repo` to `.` and rebuilt the derived graph store. The router
//! now intercepts `-h`/`--help` (before any `--` separator) and never
//! dispatches, so asking what a command does cannot do any of it.
//!
//! Groups whose own help is already safe keep it: the router forwards to the
//! group's help (dropping any subcommand) or, where the whole group checks for
//! `--help` before acting, passes the command line through unchanged.

/// How a top-level command answers `--help`.
pub enum HelpRoute {
    /// Print this text on stdout.
    Text(String),
    /// Run the command with exactly these arguments; it prints its own help.
    Native(Vec<String>),
    /// Hand the command line to the broker CLI, which answers help itself.
    Broker,
}

/// Commands whose group-level `--help` is safe and complete. Subcommand help
/// is answered with the group's help so no subcommand parser ever sees it.
const GROUP_NATIVE: &[&str] = &[
    "intents",
    "update",
    "self-update",
    "plugin",
    "ai-ready",
    "quality",
    "autofix",
];

/// Commands that check for `--help` anywhere before doing anything, so the
/// full command line can be passed through.
const PASSTHROUGH_NATIVE: &[&str] = &[
    "deploy",
    "upgrade",
    "collab",
    "env",
    "mcp",
    "storage",
    "transcripts",
];

/// Commands answered by the broker CLI's help surface.
const BROKER_HELP: &[&str] = &["broker", "certify", "init"];

/// `-h`/`--help` anywhere before a `--` command separator.
pub fn wants_help(args: &[String]) -> bool {
    args.iter()
        .take_while(|arg| *arg != "--")
        .any(|arg| arg == "-h" || arg == "--help")
}

/// How to answer `--help` for `args` (the full command line after
/// `aethyme`), or `None` when the command is unknown.
pub fn route(args: &[String]) -> Option<HelpRoute> {
    let command = args.first()?.as_str();
    if BROKER_HELP.contains(&command) {
        return Some(HelpRoute::Broker);
    }
    if PASSTHROUGH_NATIVE.contains(&command) {
        return Some(HelpRoute::Native(args.to_vec()));
    }
    if command == "quality" && args.get(1).is_some_and(|arg| arg == "code-shape") {
        return Some(HelpRoute::Native(args.to_vec()));
    }
    if GROUP_NATIVE.contains(&command) {
        return Some(HelpRoute::Native(vec![
            command.to_string(),
            "--help".to_string(),
        ]));
    }
    let (_, text) = GROUP_TEXT.iter().find(|(name, _)| *name == command)?;
    let words: Vec<&str> = args[1..]
        .iter()
        .map(String::as_str)
        .take_while(|arg| *arg != "--")
        .filter(|arg| !arg.starts_with('-'))
        .collect();
    let subcommand = words.first().copied();
    let focused = subcommand
        .map(|sub| blocks(text, &format!("  aethyme {command} {sub}")))
        .unwrap_or_default();
    Some(HelpRoute::Text(if focused.is_empty() {
        (*text).to_string()
    } else {
        focused
    }))
}

/// The usage lines starting with `prefix` and their indented descriptions.
fn blocks(text: &str, prefix: &str) -> String {
    let mut found = String::new();
    let mut in_block = false;
    for line in text.lines() {
        if line.starts_with("  aethyme ") {
            let rest = line.strip_prefix(prefix);
            in_block = rest.is_some_and(|rest| rest.is_empty() || rest.starts_with(' '));
        } else if !line.starts_with("    ") {
            in_block = false;
        }
        if in_block {
            found.push_str(line);
            found.push('\n');
        }
    }
    found
}

/// Help text for commands whose parsers do not answer `--help` themselves.
/// Each usage line starts with two spaces and `aethyme <group> <sub>`;
/// description lines are indented further.
const GROUP_TEXT: &[(&str, &str)] = &[
    (
        "content-gate",
        r#"aethyme content-gate — evaluate or compare content-gate evidence

  aethyme content-gate run <manifest.json>
    Run an uncached content check against a fresh verdict and current inputs.
    The publication host must revalidate and synchronize the final decision.
  aethyme content-gate compare-v2 <manifest.json>
    Compare experimental v2 evidence offline; never authorizes publication.
  aethyme content-gate run-v2 <manifest.json>
    Run an experimental fresh comparison; never authorizes publication.
"#,
    ),
    (
        "explore",
        r#"aethyme explore — ranked text search; prints answer-json or a brief

Usage:
  aethyme explore --request <text> --words "<likely names>" --format brief
      One call for "where is X" when you do not know the name (about 1-2 s;
      use `rg` for a name you know): a compact summary (trust, readiness,
      subsystems, verification steps) plus the top 2 verified source spans,
      at most 80 lines each. It ranks files by text match and does not read
      the symbol graph. A navigation aid, not an answer: verify the spans.
  aethyme explore [--repo <path>] --request <text> [--words <names>]
                  [--format answer-json|brief]
                  [--intent auto|default|behavior|usage_boundary_query]
                  [--detail compact|standard|full] [--depth 0-3]
                  [--max-answer-items <n>] [--show-observability]
      --repo <path>           Repository directory (default: current directory).
      --request <text>        Task or question to localize (required).
      --words <names>         Names you guess the code uses: functions, types,
                              files, options (4 to 8 of them). Searched beside
                              the request, and the two rankings are merged;
                              finds the right file far more often. Repeatable.
                              Not read by --use-graph.
      --format <format>       answer-json (default; the machine surface that
                              explore-summary and verify-targets read) or
                              brief (text; implies --show-observability and,
                              without --depth/--detail, --depth 0).
      --intent <name>         auto (default) picks from the request's verbs;
                              default|task_localization_query,
                              behavior|behavior_localization_query,
                              usage_boundary_query (needs --scope).
      --detail <level>        compact (default), standard, or full.
      --depth <0-3>           Progressive-disclosure rung; overrides --detail
                              and --max-answer-items when set.
      --max-answer-items <n>  Answer items to return (default 5; 25 for
                              usage_boundary_query).
      --show-observability    Include the observability block.
      --use-graph             Experimental: answer task and behavior intents
                              from the symbol graph store instead of text
                              search (needs a materialized store; measured
                              worse and slower, so not the default).
    usage_boundary_query only (experimental; reads the symbol graph store):
      --scope <path>          Repo-relative boundary path (required).
      --search-root <path>    Restrict evidence search; repeatable.
      --no-methods            Exclude methods from the symbol set.
      --budget-ms <n>         Time budget in ms (default 10000).
      --max-evidence-per-symbol <n>  Evidence items per symbol (default 5).
"#,
    ),
    (
        "verify-targets",
        r#"aethyme verify-targets — bounded source spans for Explore targets

Usage:
  aethyme verify-targets --from <file|-> [--repo <path>] [--max-targets <n>] [--max-lines <n>]
      --from <file|->     Saved `explore --format answer-json` output; `-` reads stdin (required).
      --repo <path>       Repository the spans are read from (default: current directory).
      --max-targets <n>   Verification targets to print, > 0 (default 2).
      --max-lines <n>     Maximum source lines per target, > 0 (default 80).
"#,
    ),
    (
        "explore-summary",
        r#"aethyme explore-summary — compact decision surface from a saved answer-json

Usage:
  aethyme explore-summary --from <file|->
      --from <file|->     Saved `explore --format answer-json` output; `-` reads stdin (required).
                          Prints the trust policy, subsystems, verification targets and steps,
                          and readiness as JSON.
"#,
    ),
    (
        "graph",
        r#"aethyme graph — experimental symbol graph: lifecycle and navigation

The symbol graph is not built by default and its caller recall is low
(measured TS 0.26). Use `rg` for names you know and `explore` for ranked
text search; verify everything these commands print against source.

Usage:
  aethyme graph status [--repo <path>] [--json]
      Report fragment, derived-store, and compatibility health (default repo: .).
  aethyme graph units [--repo <path>] [--revision <sha>] [--cursor <token>] [--limit <n>] [--json]
      Page through committed graph units; --limit 1-1000 (default 100).
  aethyme graph materialize [--repo <path>] [--json]
      Build or refresh the derived graph store from committed fragments (writes the store).
  aethyme graph refresh plan [--repo <path>] [--json | --diff]
      Regenerate fragments from committed HEAD in a disposable clone and print the plan.
  aethyme graph refresh execute --confirm <plan-sha256> [--repo <path>] [--json]
      Apply a reviewed refresh plan; refuses if state changed since the plan.
  aethyme graph refresh recover --plan <plan-sha256> [--repo <path>]
      Recover an interrupted refresh from its journal.
  aethyme graph impact --repo <path> --revision <rev> --diff <file|text>
                       [--mode calls|imports|documents] [--budget <n>] [--json]
      Impact report for a diff (path list or unified patch): callers/importers/documents, tests, configs, risk hints (budget default 128).
      A unified patch (git diff -U0) also reports changed_symbols with base-revision content digests.
  aethyme graph node <repo_path> <target> [--json-output]
      Show one node. <target>: node id, file path, area, or symbol (path::name or name).
  aethyme graph children <repo_path> <target> [--json-output]
      Contained nodes.
  aethyme graph parents <repo_path> <target> [--json-output]
      Containing nodes.
  aethyme graph callers <repo_path> <target> [--json-output]
      Call-graph callers.
  aethyme graph callees <repo_path> <target> [--json-output]
      Call-graph callees.
  aethyme graph docs <repo_path> <target> [--json-output]
      Documentation linked to the target.
  aethyme graph configs <repo_path> <target> [--json-output]
      Configuration linked to the target.
  aethyme graph expand <repo_path> <target> [--json-output]
      The target with its immediate neighborhood.
  aethyme graph overview <repo_path> [--json-output]
      Repository overview from the graph store.
"#,
    ),
    (
        "analyze",
        r#"aethyme analyze — experimental repository analyzers (read the symbol graph store)

Usage:
  aethyme analyze dead-code --repo <path> --scope <prefix> [--roots <a,b,...>]
                            [--include-methods] [--boundary outside-directory]
                            [--format summary|full-json|eval-json] [--json-output]
                            [--show-observability]
      Find functions under <prefix> with no callers outside it.
      --roots: comma-separated entry roots; --json-output implies --format full-json;
      --show-observability adds observability to eval-json.
"#,
    ),
    (
        "facts",
        r#"aethyme facts — experimental derived function facts (read the symbol graph store)

Usage:
  aethyme facts public-functions --repo <path> --scope <prefix> [--include-methods] [--json-output]
      List public functions defined under <prefix> and how each is exposed.
  aethyme facts function-usage --repo <path> --target <fn> --boundary <prefix>
                               [--roots <a,b,...>] [--json-output]
      Internal and external callers of one function (<fn>: id, name, or qualified name).
"#,
    ),
    (
        "task",
        r#"aethyme task — experimental task-scoped context from the symbol graph store

Usage:
  aethyme task pack --repo <path> --task <text> [--json-output]
      Build a context pack for the task.
  aethyme task context --repo <path> --task <text> [--content-budget <n>] [--json-output]
      Context pack with file content inlined (budget default 80000).
  aethyme task anchors --repo <path> --task <text> [--json-output]
      Anchor nodes for the task, with reasons.
  aethyme task scope --repo <path> --task <text> [--json-output]
      Suggested edit scope for the task.
  aethyme task next --repo <path> --task <text> [--json-output]
      Next nodes to inspect.
  aethyme task expand --repo <path> --node <target> [--json-output]
      Expand one node in task context.
  aethyme task explain --repo <path> [--task <text>]
      Plain-text explanation (default task: "Explain this repo").
"#,
    ),
    (
        "query",
        r#"aethyme query — experimental direct symbol graph store lookups

Usage:
  aethyme query symbol <repo_path> <query> [--json-output]
      Search symbols by name (top 20 hits).
  aethyme query deps <repo_path> <node-id>
      Files the node depends on (outgoing edges), e.g. file:<repo>:<path>.
  aethyme query impact <repo_path> <target>
      Impact frontier for the target.
"#,
    ),
    (
        "repo",
        r#"aethyme repo — repository utilities, skills, overrides, telemetry, commit hygiene

Usage:
  aethyme repo ingest <repo_path>
      Build the repository map; report file count and graph-store presence.
  aethyme repo inspect <repo_path> [--mode brief|structure|full] [--json-output]
      Show the repository map (default mode: full).
  aethyme repo warm <repo_path>
      Build the repository map once.
  aethyme repo engine-info [--repo <path>] [--check] [--json-output]
      Binary, version, graph store, and daemon status; --check exits 1 when not ready.
  aethyme repo deploy-skills <repo_path> [--force | --remove]
      Compatibility path; prefer `aethyme deploy`.
  aethyme repo compile-skills <repo_path> [--skill repo-onboarding]
      Regenerate the repo-onboarding skill files.
  aethyme repo init-onboarding-overrides <repo_path> [--force]
      Write the onboarding override template.
  aethyme repo validate-onboarding-overrides <repo_path>
      Validate the onboarding override file.
  aethyme repo init-agents-overrides <repo_path> [--force]
      Write the agents-policy override template.
  aethyme repo validate-agents-overrides <repo_path>
      Validate the agents-policy override file.
  aethyme repo experience-telemetry <repo_path> [--check] [--json-output]
      Report experience telemetry; --check exits 1 on attention signals.
  aethyme repo experience-status <repo_path> [--json-output]
      Write and print the experience-status artifacts.
  aethyme repo commit-message-template [--type <type>] [--scope <scope>]
      Print a typed commit template (defaults: fix, scope).
  aethyme repo lint-commit-message [<message_path> | --message <text>] [--json-output]
      Lint a commit message from a file, --message, or stdin.
  aethyme repo hook-envelope [--event <name>]
      Wrap stdin as a hook additionalContext envelope (default event: SessionStart).
  aethyme repo record-wrapper-invocation <repo_path> --wrapper <name> [--detail key=value ...]
      Record a wrapper invocation in the telemetry ledger (used by hooks).
  aethyme repo branches audit [<repo_path>] [--remote <name>] [--no-gh] [--json-output]
      Read-only: classify local branches as on-remote, contained, merged-via-pr, or local-only.
"#,
    ),
    (
        "hook",
        r#"aethyme hook — agent-surface hook entry point (called by the Aethyme plugin)

Usage:
  aethyme hook <SessionStart|UserPromptSubmit|PreToolUse|PostToolUse|Stop> [--repo <path>]
      Reads the event JSON on stdin and prints a hook envelope only when it has
      something new to say. SessionStart reports this checkout's broker state
      (session, worktree, blockers, advisories, commits to integrate) and ends
      in one `Next:` command. Always exits 0; any failure is silent.
      --repo <path>   Checkout to act for (default: current directory).
"#,
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn args(line: &str) -> Vec<String> {
        line.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn subcommand_help_is_focused_and_unknown_subcommands_get_the_group() {
        let Some(HelpRoute::Text(text)) = route(&args("graph materialize --help")) else {
            panic!("graph help is router text");
        };
        assert!(text.starts_with("  aethyme graph materialize"), "{text}");
        assert!(!text.contains("graph status"), "{text}");
        let Some(HelpRoute::Text(text)) = route(&args("graph nonsense --help")) else {
            panic!("graph help is router text");
        };
        assert!(text.starts_with("aethyme graph —"), "{text}");
    }

    #[test]
    fn group_native_help_drops_the_subcommand() {
        let Some(HelpRoute::Native(forwarded)) = route(&args("update check --help")) else {
            panic!("update is group-native");
        };
        assert_eq!(forwarded, args("update --help"));
    }

    #[test]
    fn help_stops_at_the_command_separator() {
        assert!(wants_help(&args("graph --help")));
        assert!(!wants_help(&args("broker exec --session 1 -- ls --help")));
    }

    #[test]
    fn removed_top_level_aliases_have_no_help_route() {
        assert!(route(&args("readiness --help")).is_none());
        assert!(route(&args("enhance deploy --help")).is_none());
        assert!(route(&args("enhance verify --help")).is_none());
    }
    #[test]
    fn code_shape_help_preserves_the_subcommand() {
        let Some(HelpRoute::Native(forwarded)) = route(&args("quality code-shape --help")) else {
            panic!("code-shape has native help");
        };
        assert_eq!(forwarded, args("quality code-shape --help"));
    }
}
