//! `aethyme broker check-contract` — the cross-process contract gate.
//!
//! Native port of `scripts/check-cross-process-contract.py`
//! (python-retirement Phase 6). The checker is CI- and gate-load-bearing
//! (`.github/workflows/cross-process-contract.yml` and the
//! `cross-process-contract` gate in `.aethyme/gates.toml`), so it had to
//! go native *before* `src/` and the Python toolchain were deleted —
//! otherwise the biggest deletion of the migration would have landed with
//! its own guard switched off.
//!
//! Why the broker crate: the broker already owns the gate runner that
//! invokes this check (`gates.rs`) and the read-only repo-inspection
//! pattern (`certify`/`init`). A check whose entire job is "inspect this
//! worktree's diff and refuse undeclared contract changes" is the same
//! shape, and living here means CI and the gate both call one shipped
//! binary rather than a checked-in script.
//!
//! A "contract change" is a diff that touches a symbol named in
//! `packages/aethyme/docs/architecture/cross-process-consumers.md` — the
//! canonical inventory of cross-process Aethyme entry points. The
//! 2026-05-08 hard-delete of the Python `explore` command broke the
//! deployed `aethyme-explore` wrapper because the consumer wasn't listed;
//! this check is the friction layer that catches the next miss.
//!
//! Logic (unchanged from the Python original):
//!
//! 1. Parse the consumers doc for inline-code symbols (backtick-wrapped
//!    tokens). These are the names whose removal has cross-process blast
//!    radius.
//! 2. Read the diff against `--base`.
//! 3. For each *removed* line, check whether it contains a tracked
//!    symbol. Removals are the dangerous direction — additions mean
//!    someone is *introducing* something, which is fine on its own.
//! 4. If any tracked symbols appear on removed lines, look for a contract
//!    decision in every source the caller names: a PR body (`--pr-body`),
//!    the commits in `<base>..HEAD` (`--commit-messages`), and, only when
//!    those declare nothing that passes, the pull requests GitHub
//!    associates with HEAD (`--merged-pr`). Missing or unjustified `none`
//!    fails and names each source it read; `introduce` / `soft-retire` /
//!    `hard-delete` passes with an informational note.
//!
//! The PR workflow and the gate pass the same decision sources, so a
//! decision accepted on a pull request is accepted again on its merge
//! commit. Before 2026-10-04 the gate read only commit messages: PR #514
//! declared its decision in the PR body, passed the PR check, and then
//! failed `Aethyme Gates` on main, where no PR body was read.
//!
//! Intentionally heuristic. False positives are acceptable — they prompt
//! a human to confirm the decision. False negatives (silently dropping a
//! tracked symbol) are the failure mode this exists to prevent.
//!
//! Exit codes:
//!   0 — clean, or contract decision documented.
//!   1 — contract change detected without a documented decision.
//!   2 — invocation error (bad args, missing files).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

#[path = "contract_check/args.rs"]
mod args;
#[path = "contract_check/command.rs"]
mod command;
#[path = "contract_check/consumers.rs"]
mod consumers;
#[path = "contract_check/decision.rs"]
mod decision;
#[path = "contract_check/diff.rs"]
mod diff;
#[path = "contract_check/diff_walk.rs"]
mod diff_walk;
#[path = "contract_check/judging.rs"]
mod judging;
#[path = "contract_check/justification.rs"]
mod justification;
#[path = "contract_check/lexing.rs"]
mod lexing;
#[path = "contract_check/matcher.rs"]
mod matcher;
#[path = "contract_check/pr_lookup.rs"]
mod pr_lookup;
#[path = "contract_check/pr_sources.rs"]
mod pr_sources;
#[path = "contract_check/symbols.rs"]
mod symbols;
#[path = "contract_check/touched.rs"]
mod touched;
#[path = "contract_check/verdict.rs"]
mod verdict;

use args::commit_message_source;
use args::parse_args;
use args::repo_root;
use args::text_consumer_checks;
pub use command::run;
pub use consumers::find_text_consumer_violations;
use decision::preflight_decision_after_scan;
#[cfg(test)]
use decision::validate_submit_decision;
use diff::read_diff_between;
use diff::read_requested_diff;
use diff_walk::visit_changed_lines;
use diff_walk::visit_diff_filepairs;
pub use judging::judge;
#[cfg(test)]
use justification::commit_line_decisions;
pub use justification::parse_contract_decision;
pub use justification::parse_contract_justification;
use lexing::expect;
use lexing::expect_checked;
use lexing::skip_ws;
#[cfg(test)]
use matcher::build_literal_fallback;
use matcher::build_symbol_matcher;
use matcher::literal_symbol_match_count;
#[cfg(test)]
#[cfg(test)]
use matcher::literal_symbol_matches;
pub use pr_lookup::associated_pull_requests;
use pr_sources::associated_pull_request_sources;
pub use symbols::extract_tracked_symbols;
#[cfg(test)]
use symbols::inline_code_tokens;
pub use touched::find_touched_symbols;
#[cfg(test)]
use touched::find_touched_symbols_by_filepair;
#[cfg(test)]
use touched::find_touched_symbols_with_limit;
pub use verdict::decide;
pub use verdict::failure_message;

/// Tokens shorter than this are too noisy to track (`a`, `it`, `of`).
const MIN_SYMBOL_LEN: usize = 4;

/// Bound literal source bytes and the borrowed matcher index for one contract
/// scan. A larger registry fails as an unknown scan, never clean.
const MAX_SYMBOL_PATTERN_BYTES: usize = 4 * 1024 * 1024;

const MAX_SYMBOL_SET_SIZE_BYTES: usize = 16 * 1024 * 1024;

/// Path of the consumers registry, relative to the repository root.
pub const DEFAULT_CONSUMERS_DOC: &str =
    "packages/aethyme/docs/architecture/cross-process-consumers.md";

/// python-retirement Phase 5.5/6: deployed templates project Explore with
/// `aethyme explore-summary --from <json>` and emit their SessionStart
/// envelope with `aethyme repo hook-envelope`. Any reference to a Python
/// interpreter in a canonical text consumer is stale — the product path
/// must work with no Python on PATH (Phase 6 exit criterion).
const STALE_PYTHON_INVOCATIONS: &[&str] = &[
    "python -m src.cli explore",
    ".venv/bin/python -m src.cli explore",
    "\"$AETHYME_PY\" -m src.cli explore",
    "\"$AETHYME_ROOT/.venv/bin/python\" -m src.cli explore",
    ".venv/bin/python",
    "$AETHYME_PY",
];

/// Canonical text consumers scanned for stale invocations, relative to
/// the repository root.
const TEXT_CONSUMER_PATHS: &[&str] = &[
    "packages/aethyme/skills/aethyme/SKILL.md",
    "packages/aethyme/skills/aethyme/AGENTS.md",
    "packages/aethyme/skills/aethyme/references/explore.md",
];

/// Phrases that mark a mention as documentation-of-removal rather than an
/// executable example.
const REMOVAL_MARKERS: &[&str] = &["do not run", "not a valid command", "was removed"];

const USAGE: &str = "\
usage: aethyme broker check-contract [--base <ref>] [--pr-body <file>]
                                     [--commit-messages] [--merged-pr] [--committed]
                                     [--consumers-doc <file>]

Refuse diffs that remove cross-process symbols without a declared
contract decision.

  --base <ref>            base ref to diff against (default: origin/main)
  --pr-body <file>        file containing the PR body (or any text),
                          parsed for the contract decision
  --committed             compare base to HEAD instead of the working tree
  --commit-messages       also read the messages of the commits in
                          <base>..HEAD
  --merged-pr             when no other source declares a decision, ask
                          GitHub (through `gh`) for the pull requests
                          associated with HEAD and read their bodies; an
                          unavailable lookup is reported, never passed
  --consumers-doc <file>  override the consumers registry path
                          (default: <repo>/packages/aethyme/docs/\
architecture/cross-process-consumers.md)

Exit codes: 0 clean/declared, 1 undeclared contract change, 2 bad usage.
";

struct Args {
    base: String,
    pr_body: Option<PathBuf>,
    commit_messages: bool,
    merged_pr: bool,
    committed: bool,
    consumers_doc: Option<PathBuf>,
}

/// One place a contract decision may be declared, and what reading it gave:
/// its text, or why it could not be read.
///
/// Sources are kept apart rather than concatenated up front so that a failure
/// can say where it looked. The gate that turned main red on 2026-10-04 read
/// only commit messages while its error blamed the "PR body", and the PR body
/// was exactly where the decision was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecisionSource {
    pub label: String,
    pub text: Result<String, String>,
}

/// What the declared decisions, taken together, amount to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// `introduce` / `soft-retire` / `hard-delete`, found in `source`.
    Declared { decision: Decision, source: String },
    /// `none`, with a `Contract justification:` line.
    JustifiedNone {
        source: String,
        justification: String,
    },
    /// `none`, and nothing says why the finding is spurious.
    UnjustifiedNone,
    /// No source declares anything.
    Undeclared,
}

/// Return `{symbol: [diff_line, …]}` for tracked symbols whose removal
/// appears in the diff. Only removals are inspected:
///
/// - Added lines mentioning a tracked symbol are usually new consumers —
///   those should be added to the registry, but they don't break anything
///   by being added.
/// - Removed lines are the operation that breaks downstream consumers
///   (the entry point is gone; callers crash).
///
/// A symbol is only reported when at least one Git filepair reduces its
/// occurrences: removed-count > added-count within that filepair. Additions
/// in unrelated files cannot cancel a removal. Rewriting a line — which is how
/// every edit to a registry row appears, since a row is one long line — shows
/// each of its symbols as both removed and added in the same filepair, and
/// reduces nothing.
/// Counting only removals flagged those rewrites (2026-08-07 sweep hit
/// this while repairing a stale row), and the only way past the gate was
/// to attach an introduce/soft-retire/hard-delete label to a change that
/// did none of those things. A guard that can only be satisfied by
/// mislabelling corrupts the signal it exists to give, so it counts both
/// sides now.
struct TrackedSymbolMatcher<'a> {
    symbols: Vec<&'a str>,
    fallbacks: Vec<Vec<usize>>,
}

/// Tracked cross-process symbols a diff touches, for the change
/// classification (#584).
///
/// `Ok(empty)` when the repository carries no consumer inventory at
/// `doc_relative`: nothing is tracked, so nothing can be touched. `Err` when the
/// inventory exists but cannot be read or yields no symbols, which the caller
/// reports as an unknown scan rather than a clean one.
pub fn touched_symbols_for_classification(
    repo_root: &Path,
    doc_relative: &str,
    diff_lines: &[String],
) -> Result<Vec<String>, String> {
    let doc = repo_root.join(doc_relative);
    let text = match std::fs::read_to_string(&doc) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(format!("could not read {}: {error}", doc.display())),
    };
    let tracked = extract_tracked_symbols(&text);
    if tracked.is_empty() {
        return Err(format!(
            "could not extract tracked symbols from {}",
            doc.display()
        ));
    }
    Ok(find_touched_symbols(diff_lines, &tracked)?
        .into_keys()
        .collect())
}

/// Check a broker submission's contract decision before its gates start.
///
/// The merged-tree gate stays authoritative. It reads the broker's
/// verification commit, a local commit GitHub has never seen, whose message
/// carries only the `Contract decision:` and `Contract justification:` lines
/// copied from the session's pending commits (`merge.rs`). Its `--merged-pr`
/// lookup therefore cannot find a pull request. So this preflight judges
/// exactly those commit messages: a decision that only a PR body declares
/// would fail the gate, and is refused here before the gates start building.
///
/// `Err` means the preflight could not inspect the session; a refusal is
/// `Ok(Err(message))`, so a caller can tell the two apart.
pub fn preflight_submit_decision(
    repo_root: &Path,
    base: &str,
    pending_commit_messages: &str,
) -> Result<Result<(), String>, String> {
    preflight_submit_decision_with(repo_root, || {
        Ok((base.to_owned(), pending_commit_messages.to_owned()))
    })
}

/// Planning can replay a long history. Ask for the submission base and
/// pending messages only when there are consumers to check.
pub(crate) fn preflight_submit_decision_with(
    repo_root: &Path,
    plan: impl FnOnce() -> Result<(String, String), String>,
) -> Result<Result<(), String>, String> {
    let consumers_doc = repo_root.join(DEFAULT_CONSUMERS_DOC);
    let doc_text = match std::fs::read_to_string(&consumers_doc) {
        Ok(doc_text) => doc_text,
        // The broker is also used in repositories that do not carry Aethyme's
        // consumer inventory. Without that inventory there are no tracked
        // symbols to preflight; the merged-tree gate remains authoritative.
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Ok(())),
        Err(error) => {
            return Err(format!(
                "could not read {}: {error}",
                consumers_doc.display()
            ));
        }
    };
    let tracked = extract_tracked_symbols(&doc_text);
    if tracked.is_empty() {
        return Err(format!(
            "could not extract tracked symbols from {}",
            consumers_doc.display()
        ));
    }
    // Committed work only: uncommitted edits never integrate, so they must not
    // decide whether a submission is refused.
    let (base, pending_commit_messages) = plan()?;
    let diff_lines = read_diff_between(repo_root, &base, "HEAD")
        .map_err(|message| format!("could not diff {base}..HEAD: {message}"))?;
    let scan = find_touched_symbols(&diff_lines, &tracked);
    Ok(preflight_decision_after_scan(
        scan,
        &pending_commit_messages,
    ))
}

/// The contract decision an author declared.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    None,
    Introduce,
    SoftRetire,
    HardDelete,
}

/// Find the contract decision the author declared.
///
/// Two accepted spellings:
/// - PR template checkbox: `- [x] **<label>**` (the GitHub PR path).
/// - Commit-message line: `Contract decision: <label>` (the broker path,
///   where submissions have no PR body and the decision lives in commit
///   messages — added 2026-07-27 when the checker became a broker gate;
///   the 12-day `query deps` break shipped through a broker submission
///   the PR-only checker never saw).
///
/// If neither appears, the contract is undeclared. When several are
/// declared (mistake or indecision), the most-restrictive wins so a
/// co-checked `none` cannot fool the check.
/// Shortest justification that says anything. Long enough to exclude "n/a"
/// and "see above", short enough not to demand an essay.
const MIN_JUSTIFICATION_CHARS: usize = 24;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_tracked_symbols_strips_short_and_noisy_tokens() {
        // The MIN_SYMBOL_LEN cutoff drops tokens like `a`, `it`, `of`
        // that would otherwise produce thousands of false positives.
        let sample = "First, see `foo` (too short — dropped).\n\
             Second, `aethyme-explore` is tracked.\n\
             Third, `usage_boundary_query` is tracked.\n\
             Bare numbers `2024` should be dropped (excluded).\n\
             ALLCAPS `TODO` should be dropped (excluded).\n";
        let tracked = extract_tracked_symbols(sample);
        assert!(tracked.contains("aethyme-explore"));
        assert!(tracked.contains("usage_boundary_query"));
        assert!(!tracked.contains("foo"));
        assert!(!tracked.contains("2024"));
        assert!(!tracked.contains("TODO"));
    }

    /// Regression, 2026-11-07: the consumers doc backticks `true` when it
    /// describes a field value, so replacing a bool argument at 19 call sites
    /// failed the gate on main for a change that touched no contract.
    #[test]
    fn extract_tracked_symbols_drops_bare_literals_but_keeps_field_values() {
        let sample = "`safe_to_use_as_answer` is `true`, `false` or `null`; \
             `status: degraded` keeps its shape.\n";
        let tracked = extract_tracked_symbols(sample);
        assert!(tracked.contains("safe_to_use_as_answer"));
        assert!(tracked.contains("status: degraded"));
        for literal in ["true", "false", "null"] {
            assert!(!tracked.contains(literal), "{literal}");
        }
    }

    #[test]
    fn commit_line_decisions_reads_the_label() {
        assert_eq!(
            commit_line_decisions("Contract decision: hard-delete (src/ is gone)\n"),
            vec![Decision::HardDelete]
        );
        assert_eq!(
            commit_line_decisions("  contract decision:none\n"),
            vec![Decision::None]
        );
        assert!(commit_line_decisions("Contract decision: bogus\n").is_empty());
    }

    /// Regression, 2026-08-06: the prefix comparison sliced the line at a
    /// BYTE offset, so a body line whose 18th byte landed inside a
    /// multi-byte character panicked the whole checker — taking the
    /// `cross-process-contract` gate down with it. Found by running the
    /// gate over this very migration's commit bodies.
    #[test]
    fn commit_line_decisions_survives_multibyte_lines() {
        // The em dash straddles byte 18 of this line.
        let body = "Rationale: this — an em dash — sits across the prefix window.\n\
             Contract decision: none (still parsed)\n";
        assert_eq!(commit_line_decisions(body), vec![Decision::None]);
        // Shorter than the prefix, and non-ASCII: must not panic either.
        assert!(commit_line_decisions("é\n").is_empty());
    }

    #[test]
    fn inline_code_scan_matches_regex_backtracking() {
        assert_eq!(inline_code_tokens("``xyzw``"), vec!["xyzw".to_string()]);
        assert_eq!(
            inline_code_tokens("`abcd` and `efgh`"),
            vec!["abcd".to_string(), "efgh".to_string()]
        );
        // An unpaired backtick opens nothing.
        assert_eq!(inline_code_tokens("`abcd` and `efgh"), vec!["abcd"]);
        // Content cannot span lines.
        assert!(inline_code_tokens("`abcd\nefgh`").is_empty());
    }

    fn tracked_explore() -> BTreeSet<String> {
        ["aethyme-explore".to_string()].into_iter().collect()
    }

    fn diff_of(lines: &[&str]) -> Vec<String> {
        lines.iter().map(|s| s.to_string()).collect()
    }

    /// A tracked name inside a longer identifier is a different name.
    ///
    /// Deleting `changed_paths: Vec::new()` was reported as removing the
    /// tracked `paths`, and once reported there is no truthful label left:
    /// `none` is refused, and every other label asserts a retirement that did
    /// not happen (#263).
    #[test]
    fn a_tracked_name_inside_a_longer_identifier_is_not_a_removal() {
        let tracked = BTreeSet::from(["paths".to_string(), "graph".to_string()]);
        let diff = vec![
            "-            changed_paths: Vec::new(),".to_string(),
            "-    let graphs = load();".to_string(),
            "-    call_graph_builder();".to_string(),
        ];
        assert!(
            find_touched_symbols(&diff, &tracked).unwrap().is_empty(),
            "changed_paths, graphs and call_graph_builder are other names"
        );
    }

    /// The narrowing must not cost the detection the check exists for.
    ///
    /// Command names reach their dispatch as string literals, so a removal
    /// inside quotes is exactly the case worth catching.
    #[test]
    fn a_standalone_tracked_name_is_still_a_removal_even_in_a_string() {
        let tracked = BTreeSet::from(["paths".to_string(), "graph".to_string()]);
        let diff = vec![
            "-        \"graph\" => run_graph(tail),".to_string(),
            "-    let paths = collect();".to_string(),
        ];
        let findings = find_touched_symbols(&diff, &tracked).unwrap();
        assert_eq!(findings.len(), 2, "both removals must still be reported");
        assert!(findings.contains_key("graph"));
        assert!(findings.contains_key("paths"));
    }

    /// Hyphens belong to CLI spellings, so they join rather than separate.
    #[test]
    fn a_hyphenated_name_does_not_match_a_longer_hyphenated_one() {
        let tracked = BTreeSet::from(["check-contract".to_string()]);
        let removed_longer = vec!["-    run(\"check-contract-plan\");".to_string()];
        assert!(
            find_touched_symbols(&removed_longer, &tracked)
                .unwrap()
                .is_empty()
        );
        let removed_exact = vec!["-    run(\"check-contract\");".to_string()];
        assert_eq!(
            find_touched_symbols(&removed_exact, &tracked)
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn find_touched_symbols_only_flags_removals() {
        // Added lines mentioning a tracked symbol are usually new
        // consumers — they don't break things by being added. A pure
        // removal, with nothing added back, is the dangerous direction.
        let diff = diff_of(&[
            "--- a/foo",
            "+++ b/foo",
            "+ adding some-other-thing (this is fine)",
            "  context line mentions aethyme-explore (unchanged)",
            "- removing aethyme-explore (this is the dangerous direction)",
        ]);
        let findings = find_touched_symbols(&diff, &tracked_explore()).unwrap();
        let hits = findings.get("aethyme-explore").expect("symbol flagged");
        assert_eq!(hits.len(), 1);
        assert!(hits[0].starts_with('-'));
    }

    #[test]
    fn find_touched_symbols_ignores_in_place_rewrites() {
        // Editing a registry row rewrites one long line, so every symbol
        // in it appears as both removed and added. Nothing is reduced,
        // so nothing is flagged — otherwise the only way to reword a row
        // is to attach a contract label to a change that retires nothing.
        let diff = diff_of(&[
            "--- a/registry.md",
            "+++ b/registry.md",
            "- | `aethyme-explore` | old wording |",
            "+ | `aethyme-explore` | new wording |",
        ]);
        assert!(
            find_touched_symbols(&diff, &tracked_explore())
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn find_touched_symbols_flags_a_net_reduction() {
        // Two mentions removed, one added back: the symbol lost ground,
        // so the author still owes a decision.
        let diff = diff_of(&[
            "--- a/registry.md",
            "+++ b/registry.md",
            "- row one cites `aethyme-explore`",
            "- row two cites `aethyme-explore`",
            "+ merged row cites `aethyme-explore`",
        ]);
        let findings = find_touched_symbols(&diff, &tracked_explore()).unwrap();
        assert_eq!(findings.get("aethyme-explore").map(Vec::len), Some(2));
    }

    #[test]
    fn find_touched_symbols_does_not_cancel_across_filepairs() {
        let tracked = tracked_explore();
        let diff = diff_of(&[
            "diff --git a/src/old.rs b/src/old.rs",
            "--- a/src/old.rs",
            "+++ b/src/old.rs",
            "@@ -1 +0,0 @@",
            "-removed aethyme-explore",
            "diff --git a/vendor/new.rs b/vendor/new.rs",
            "new file mode 100644",
            "--- /dev/null",
            "+++ b/vendor/new.rs",
            "@@ -0,0 +1 @@",
            "+added aethyme-explore",
        ]);

        let findings = find_touched_symbols(&diff, &tracked).unwrap();

        assert_eq!(findings.get("aethyme-explore").map(Vec::len), Some(1));
        assert_eq!(findings["aethyme-explore"][0], "-removed aethyme-explore");
    }

    #[test]
    fn find_touched_symbols_counts_each_symbol_independently_per_filepair() {
        let tracked = BTreeSet::from([
            "aethyme-explore".to_string(),
            "usage_boundary_query".to_string(),
        ]);
        let diff = diff_of(&[
            "diff --git a/src/registry.md b/src/registry.md",
            "--- a/src/registry.md",
            "+++ b/src/registry.md",
            "@@ -1 +1 @@",
            "-removed aethyme-explore",
            "+added usage_boundary_query",
        ]);

        let findings = find_touched_symbols(&diff, &tracked).unwrap();

        assert!(findings.contains_key("aethyme-explore"));
        assert!(!findings.contains_key("usage_boundary_query"));
    }

    #[test]
    fn find_touched_symbols_keeps_a_rename_as_one_filepair() {
        let tracked = tracked_explore();
        let balanced_rename = diff_of(&[
            "diff --git a/src/old.rs b/src/new.rs",
            "similarity index 80%",
            "rename from src/old.rs",
            "rename to src/new.rs",
            "--- a/src/old.rs",
            "+++ b/src/new.rs",
            "@@ -1 +1 @@",
            "-old aethyme-explore wording",
            "+new aethyme-explore wording",
        ]);
        let unbalanced_rename = diff_of(&[
            "diff --git a/src/old.rs b/src/new.rs",
            "similarity index 80%",
            "rename from src/old.rs",
            "rename to src/new.rs",
            "--- a/src/old.rs",
            "+++ b/src/new.rs",
            "@@ -1 +0,0 @@",
            "-old aethyme-explore wording",
        ]);

        assert!(
            find_touched_symbols(&balanced_rename, &tracked)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            find_touched_symbols(&unbalanced_rename, &tracked)
                .unwrap()
                .get("aethyme-explore")
                .map(Vec::len),
            Some(1)
        );
    }

    #[test]
    fn find_touched_symbols_skips_matcher_for_addition_only_filepairs() {
        let diff = diff_of(&[
            "diff --git a/src/old.rs b/src/old.rs",
            "--- a/src/old.rs",
            "+++ b/src/old.rs",
            "@@ -1 +0,0 @@",
            "-removed aethyme-explore",
            "diff --git a/vendor/generated.rs b/vendor/generated.rs",
            "new file mode 100644",
            "--- /dev/null",
            "+++ b/vendor/generated.rs",
            "@@ -0,0 +1,2 @@",
            "+generated aethyme-explore",
            "+generated aethyme-explore again",
        ]);
        let mut matched_bodies = Vec::new();

        let findings =
            find_touched_symbols_by_filepair(&diff, &["aethyme-explore"], |body, visit_match| {
                matched_bodies.push(body.to_string());
                if body.contains("aethyme-explore") {
                    visit_match(0);
                }
            });

        assert_eq!(findings.get("aethyme-explore").map(Vec::len), Some(1));
        assert_eq!(matched_bodies, vec!["removed aethyme-explore".to_string()]);
    }

    #[test]
    fn find_touched_symbols_counts_triple_prefix_lines_inside_hunks() {
        let tracked = tracked_explore();
        let removal = diff_of(&[
            "diff --git a/src/contract.rs b/src/contract.rs",
            "--- a/src/contract.rs",
            "+++ b/src/contract.rs",
            "@@ -1 +0,0 @@",
            "--- aethyme-explore",
        ]);
        let balanced = diff_of(&[
            "diff --git a/src/contract.rs b/src/contract.rs",
            "--- a/src/contract.rs",
            "+++ b/src/contract.rs",
            "@@ -1 +1 @@",
            "--- aethyme-explore",
            "+++ aethyme-explore",
        ]);

        assert_eq!(
            find_touched_symbols(&removal, &tracked)
                .unwrap()
                .get("aethyme-explore")
                .map(Vec::len),
            Some(1)
        );
        assert!(
            find_touched_symbols(&balanced, &tracked)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn find_touched_symbols_keeps_headerless_helpers_as_one_filepair() {
        let diff = diff_of(&["-removed aethyme-explore", "+rewritten aethyme-explore"]);

        assert!(
            find_touched_symbols(&diff, &tracked_explore())
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn find_touched_symbols_skips_diff_headers() {
        // `--- a/foo` starts with `-` and would otherwise be
        // misclassified as a removal.
        let tracked: BTreeSet<String> = ["aethyme-explore".to_string()].into_iter().collect();
        let diff: Vec<String> = [
            "--- a/aethyme-explore",
            "+++ b/aethyme-explore",
            "-some other line",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert!(find_touched_symbols(&diff, &tracked).unwrap().is_empty());
    }

    #[test]
    fn unicode_letters_are_identifier_boundaries() {
        let tracked = BTreeSet::from(["paths".to_string()]);
        let diff = vec!["- épathsé".to_string(), "- «paths»".to_string()];

        let findings = find_touched_symbols(&diff, &tracked).unwrap();

        assert_eq!(findings.get("paths").map(Vec::len), Some(1));
        assert_eq!(findings["paths"][0], "- «paths»");
    }

    #[test]
    fn punctuation_bearing_symbols_match_literally_and_can_overlap() {
        let tracked = BTreeSet::from(["foo.bar".to_string(), "bar.baz".to_string()]);
        let diff = vec!["- foo.bar.baz".to_string()];

        let findings = find_touched_symbols(&diff, &tracked).unwrap();

        assert_eq!(
            findings.keys().map(String::as_str).collect::<Vec<_>>(),
            vec!["bar.baz", "foo.bar"]
        );
    }

    #[test]
    fn repeated_occurrences_count_when_reflowed_or_removed() {
        let tracked = BTreeSet::from(["foo.bar".to_string()]);
        let reflow = diff_of(&["- foo.bar", "- foo.bar", "+ foo.bar foo.bar"]);
        assert!(find_touched_symbols(&reflow, &tracked).unwrap().is_empty());
        let removed = diff_of(&["- foo.bar foo.bar", "+ foo.bar"]);
        assert_eq!(
            find_touched_symbols(&removed, &tracked)
                .unwrap()
                .get("foo.bar")
                .map(Vec::len),
            Some(1),
            "retain the matching line once despite multiple occurrences"
        );
    }

    #[test]
    fn rejected_utf8_adjacent_match_does_not_split_the_next_search_offset() {
        let tracked = BTreeSet::from(["éé".to_string()]);
        let diff = vec!["- xéé éé".to_string()];

        let findings = find_touched_symbols(&diff, &tracked).unwrap();

        assert_eq!(findings.get("éé").map(Vec::len), Some(1));
    }

    #[test]
    fn tracked_fields_do_not_match_inside_unicode_identifiers() {
        let tracked = BTreeSet::from(["code".to_string()]);
        let unrelated = diff_of(&["- let écode = 1;", "- let codeé = 2;"]);
        assert!(
            find_touched_symbols(&unrelated, &tracked)
                .unwrap()
                .is_empty()
        );
        let field = diff_of(&["- \"code\": 2"]);
        assert!(
            find_touched_symbols(&field, &tracked)
                .unwrap()
                .contains_key("code")
        );
    }

    #[test]
    fn empty_symbols_are_ignored_like_the_previous_matcher() {
        let tracked = BTreeSet::from([String::new()]);
        let diff = vec!["- any removed line".to_string()];

        assert!(find_touched_symbols(&diff, &tracked).unwrap().is_empty());
    }

    #[test]
    fn literal_search_matches_independent_regex_boundary_oracle() {
        let symbols = ["foo", "foo.bar", ".bar", "aba", "éé", "é.é", "a+b", "[x]"];
        let edges = ["", " ", "x", "_", "-", ".", "é", "\n"];
        for symbol in symbols {
            let oracle = regex::Regex::new(&format!(
                r"(?:\A|[^\p{{Alphabetic}}\p{{Number}}_-]){}(?:\z|[^\p{{Alphabetic}}\p{{Number}}_-])",
                regex::escape(symbol)
            ))
            .unwrap();
            for left in edges {
                for right in edges {
                    for body in [
                        format!("{left}{symbol}{right}"),
                        format!("x{symbol} {left}{symbol}{right}"),
                        format!("{left}{symbol}{symbol}{right}"),
                    ] {
                        assert_eq!(
                            literal_symbol_matches(
                                &body,
                                symbol,
                                &build_literal_fallback(symbol).unwrap()
                            ),
                            oracle.is_match(&body),
                            "symbol={symbol:?}, body={body:?}"
                        );
                    }
                }
            }
        }
        assert!(literal_symbol_matches(
            "xé.é.é",
            "é.é",
            &build_literal_fallback("é.é").unwrap()
        ));
        assert!(literal_symbol_matches(
            "xa.a.a",
            "a.a",
            &build_literal_fallback("a.a").unwrap()
        ));
    }

    #[test]
    fn long_rejected_overlaps_use_linear_fallback() {
        let symbol = "a".repeat(1024 * 1024);
        let body = "a".repeat(2 * 1024 * 1024);
        let fallback = build_literal_fallback(&symbol).unwrap();
        assert!(!literal_symbol_matches(&body, &symbol, &fallback));
        let body = format!("{body} {symbol}");
        assert!(literal_symbol_matches(&body, &symbol, &fallback));
    }

    #[test]
    fn large_literal_inventory_keeps_filepair_accounting() {
        let tracked: BTreeSet<String> = (0..2048)
            .map(|id| format!("contract-entry-{id:04}"))
            .collect();
        let row = tracked.iter().cloned().collect::<Vec<_>>().join(" ");
        let diff = vec![
            "diff --git a/registry b/registry".to_string(),
            format!("-{row}"),
            format!("+{row}"),
            "diff --git a/entry b/entry".to_string(),
            "-contract-entry-1024".to_string(),
            "diff --git a/other b/other".to_string(),
            "+contract-entry-1024".to_string(),
        ];
        let findings = find_touched_symbols(&diff, &tracked).unwrap();
        assert_eq!(
            findings.keys().map(String::as_str).collect::<Vec<_>>(),
            vec!["contract-entry-1024"]
        );
        assert_eq!(findings["contract-entry-1024"].len(), 1);
    }

    #[test]
    fn matcher_budget_includes_overlap_fallback_tables() {
        let tracked = BTreeSet::from(["a".repeat(1024)]);
        assert!(build_symbol_matcher(&tracked, 2048).is_err());
    }

    #[test]
    fn matcher_size_limit_fails_instead_of_returning_no_findings() {
        let tracked = BTreeSet::from(["aethyme-explore".to_string()]);

        assert!(build_symbol_matcher(&tracked, 1).is_err());
    }

    #[test]
    fn submit_preflight_refuses_when_symbol_scanning_fails() {
        let tracked = BTreeSet::from(["aethyme-explore".to_string()]);
        let diff = vec!["- aethyme-explore".to_string()];
        let scan = find_touched_symbols_with_limit(&diff, &tracked, 1);

        let verdict = preflight_decision_after_scan(scan, "");

        assert!(matches!(
            verdict,
            Err(message) if message.contains("could not scan tracked contract symbols")
        ));
    }

    /// A justification has to say something. Token reasons would make the
    /// escape hatch a rubber stamp, which is worse than not having one.
    #[test]
    fn a_token_justification_is_not_a_justification() {
        for weak in ["n/a", "see above", "spurious", "  ", "false positive"] {
            assert_eq!(
                parse_contract_justification(&format!("Contract justification: {weak}")),
                None,
                "{weak:?} should not count as a stated reason"
            );
        }
    }

    /// A real reason is accepted, and is returned verbatim so it can be
    /// printed beside the finding rather than replacing it.
    #[test]
    fn a_stated_reason_is_accepted_and_preserved() {
        let body = "## Contract decision\n\n- [x] **none**\n\n                    Contract justification: the name appears only inside a deleted \
                    error-message string; no entry point changes.\n";
        let reason = parse_contract_justification(body).expect("a real reason is accepted");
        assert!(reason.starts_with("the name appears only inside"));
        assert!(reason.ends_with("no entry point changes."));
    }

    /// The marker must be a line of its own, not a phrase in prose, so that
    /// discussing the mechanism in a PR body does not silently satisfy it.
    #[test]
    fn prose_mentioning_the_marker_does_not_justify() {
        let body = "We considered whether a Contract justification: line would help here.";
        assert_eq!(parse_contract_justification(body), None);
    }

    #[test]
    fn parse_contract_decision_picks_checked_label() {
        assert_eq!(
            parse_contract_decision("- [x] **soft-retire** — deprecated"),
            Some(Decision::SoftRetire)
        );
    }

    #[test]
    fn parse_contract_decision_returns_none_when_unchecked() {
        assert_eq!(
            parse_contract_decision("- [ ] **none**\n- [ ] **introduce**"),
            None
        );
    }

    #[test]
    fn parse_contract_decision_prefers_most_restrictive_when_multiple() {
        // A co-checked `none` must not fool the check.
        assert_eq!(
            parse_contract_decision("- [x] **none**\n- [x] **hard-delete**\n"),
            Some(Decision::HardDelete)
        );
    }

    #[test]
    fn parse_contract_decision_accepts_commit_message_line() {
        // Broker submissions have no PR body; the decision lives in
        // commit messages and the gate feeds `git log` output as the body.
        let body = "Fix the deps wrapper\n\nContract decision: soft-retire\n\nCo-Authored-By: x";
        assert_eq!(parse_contract_decision(body), Some(Decision::SoftRetire));
    }

    #[test]
    fn parse_contract_decision_commit_line_is_case_insensitive_and_wins_by_tier() {
        let body = "commit A\n\ncontract decision: NONE\n\n\
             commit B\n\nContract decision: hard-delete\n";
        assert_eq!(parse_contract_decision(body), Some(Decision::HardDelete));
    }

    #[test]
    fn parse_contract_decision_ignores_prose_mentions() {
        // A sentence merely *discussing* decisions must not count as one.
        assert_eq!(
            parse_contract_decision("We should think about the contract decision: maybe later."),
            None
        );
    }

    #[test]
    fn parse_contract_decision_handles_empty_body() {
        assert_eq!(parse_contract_decision(""), None);
    }

    #[test]
    fn committed_diff_ignores_uncommitted_edits_but_default_keeps_them() {
        let repo = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let mut command = crate::git::git_command();
            crate::git::remove_git_environment(&mut command);
            let output = command
                .args([
                    "-c",
                    "core.hooksPath=/dev/null",
                    "-c",
                    "commit.gpgsign=false",
                ])
                .args(args)
                .current_dir(repo.path())
                .env("GIT_AUTHOR_NAME", "test")
                .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
                .env("GIT_COMMITTER_NAME", "test")
                .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "git failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        git(&["init", "-q"]);
        std::fs::write(repo.path().join("tracked"), "base\n").unwrap();
        git(&["add", "tracked"]);
        git(&["commit", "-qm", "base"]);
        std::fs::write(repo.path().join("tracked"), "committed\n").unwrap();
        git(&["commit", "-qam", "candidate"]);
        std::fs::write(repo.path().join("tracked"), "staged\n").unwrap();
        git(&["add", "tracked"]);
        let staged = read_requested_diff(repo.path(), "HEAD^", false)
            .unwrap()
            .join("\n");
        assert!(staged.contains("+staged"));
        std::fs::write(repo.path().join("tracked"), "uncommitted\n").unwrap();

        let committed = read_requested_diff(repo.path(), "HEAD^", true)
            .unwrap()
            .join("\n");
        let working = read_requested_diff(repo.path(), "HEAD^", false)
            .unwrap()
            .join("\n");
        assert!(committed.contains("+committed"));
        assert!(!committed.contains("+uncommitted"));
        assert!(working.contains("+uncommitted"));
        assert!(
            parse_args(&["--committed".into()])
                .unwrap()
                .unwrap()
                .committed
        );
        assert!(!parse_args(&[]).unwrap().unwrap().committed);
    }

    #[test]
    fn submit_preflight_passes_without_tracked_removals() {
        assert!(validate_submit_decision(&BTreeMap::new(), "").is_ok());
    }

    #[test]
    fn submit_preflight_skips_repositories_without_consumer_inventory() {
        let repo = tempfile::tempdir().expect("temporary repository");
        assert_eq!(
            preflight_submit_decision(repo.path(), "HEAD", ""),
            Ok(Ok(()))
        );
        assert_eq!(
            preflight_submit_decision_with(repo.path(), || panic!("unexpected plan")),
            Ok(Ok(()))
        );
    }

    #[test]
    fn submit_preflight_reads_inventory_before_planning() {
        let repo = tempfile::tempdir().unwrap();
        let doc = repo.path().join(DEFAULT_CONSUMERS_DOC);
        std::fs::create_dir_all(&doc).unwrap();
        let error =
            preflight_submit_decision_with(repo.path(), || panic!("unexpected plan")).unwrap_err();
        assert!(error.contains("could not read"));
        std::fs::remove_dir(&doc).unwrap();
        std::fs::write(&doc, [0xff]).unwrap();
        let error =
            preflight_submit_decision_with(repo.path(), || panic!("unexpected plan")).unwrap_err();
        assert!(error.contains("could not read"));
        std::fs::write(&doc, "Tracked `aethyme-explore`").unwrap();
        assert_eq!(
            preflight_submit_decision_with(repo.path(), || Err("planning failed".into())),
            Err("planning failed".into())
        );
    }

    fn tracked_removal() -> BTreeMap<String, Vec<String>> {
        BTreeMap::from([(
            "aethyme-explore".to_string(),
            vec!["-    run(\"aethyme-explore\");".to_string()],
        )])
    }

    #[test]
    fn submit_preflight_accepts_a_decision_in_a_pending_commit() {
        let messages = "fix(skills): drop the wrapper\n\nContract decision: hard-delete";
        assert!(validate_submit_decision(&tracked_removal(), messages).is_ok());
    }

    // The gate reads the broker's local verification commit, which GitHub
    // cannot associate with any pull request, so a PR body never reaches it.
    #[test]
    fn submit_preflight_refuses_a_decision_only_a_pr_body_could_declare() {
        let error = validate_submit_decision(&tracked_removal(), "fix(skills): drop the wrapper")
            .unwrap_err();
        assert!(error.contains("before any gate ran"));
        assert!(error.contains("Contract decision: <none|introduce|soft-retire|hard-delete>"));
        assert!(error.contains("to a commit message in this session"));
        assert!(error.contains("a PR body is not visible to it"));
        assert!(error.contains("pending session commit messages: no contract decision"));
        assert!(error.contains("Matched tracked symbols: aethyme-explore"));
    }

    #[test]
    fn submit_preflight_needs_a_reason_for_none_on_a_tracked_removal() {
        let error =
            validate_submit_decision(&tracked_removal(), "Contract decision: none").unwrap_err();
        assert!(error.contains("Contract justification:"));
        assert!(error.contains("before any gate ran"));
        let justified = "Contract decision: none\n\
                         Contract justification: the removed line only renames a local variable";
        assert!(validate_submit_decision(&tracked_removal(), justified).is_ok());
    }

    #[test]
    fn find_text_consumer_violations_flags_stale_executable_examples() {
        let dir = tempfile::tempdir().expect("tempdir");
        let skill = dir.path().join("SKILL.md");
        std::fs::write(
            &skill,
            "Quick start:\n\"$AETHYME_ROOT/.venv/bin/python\" -m src.cli explore --repo \"$PWD\"\n",
        )
        .expect("write");
        const PATTERNS: &[&str] = &["\"$AETHYME_ROOT/.venv/bin/python\" -m src.cli explore"];
        let violations = find_text_consumer_violations(&[(skill.clone(), PATTERNS)]);
        assert!(violations.contains_key(&skill.display().to_string()));
    }

    #[test]
    fn find_text_consumer_violations_allows_explicit_removed_command_warning() {
        let dir = tempfile::tempdir().expect("tempdir");
        let skill = dir.path().join("SKILL.md");
        std::fs::write(
            &skill,
            "Do not run `python -m src.cli explore`; it was removed.\n",
        )
        .expect("write");
        const PATTERNS: &[&str] = &["python -m src.cli explore"];
        assert!(find_text_consumer_violations(&[(skill, PATTERNS)]).is_empty());
    }

    #[test]
    fn consumers_doc_yields_real_tracked_symbols() {
        // End-to-end: the actual registry must produce a sane tracked set
        // including the high-blast-radius names. If this set is empty or
        // tiny the check silently no-ops in CI.
        let doc = repo_relative(DEFAULT_CONSUMERS_DOC);
        let text =
            std::fs::read_to_string(&doc).unwrap_or_else(|e| panic!("read {}: {e}", doc.display()));
        let tracked = extract_tracked_symbols(&text);
        assert!(
            tracked.len() >= 20,
            "tracked set suspiciously small: {}",
            tracked.len()
        );
        assert!(tracked.iter().any(|s| s.contains("aethyme-explore")));
        assert!(tracked.iter().any(|s| s.contains("SKILL.md")));
    }

    fn source(label: &str, text: &str) -> DecisionSource {
        DecisionSource {
            label: label.to_string(),
            text: Ok(text.to_string()),
        }
    }

    /// The main-branch shape of #514: the merged commits carry no decision,
    /// the PR body does. The gate must accept on main what the PR check
    /// accepted on the pull request.
    #[test]
    fn a_decision_only_in_the_merged_pr_body_passes() {
        let commits = vec![source(
            "commit messages HEAD~1..HEAD",
            "Merge pull request #514 from schiste/agent/x\n\nfix(broker): report behind\n",
        )];
        let lookup = || {
            vec![source(
                "PR #514 body (associated with HEAD 43e61fc8)",
                "## Summary\n\nContract decision: introduce\n",
            )]
        };
        let (_, verdict) = decide(commits, Some(&lookup));
        assert_eq!(
            verdict,
            Verdict::Declared {
                decision: Decision::Introduce,
                source: "PR #514 body (associated with HEAD 43e61fc8)".to_string(),
            }
        );
    }

    /// Reading more sources must not weaken the check: nothing declared
    /// anywhere still fails, and the refusal names every place it read.
    #[test]
    fn no_decision_anywhere_still_fails_and_names_each_source() {
        let commits = vec![source("commit messages abc..HEAD", "fix: thing\n")];
        let lookup = || vec![source("PR #9 body (associated with HEAD abc)", "Summary\n")];
        let (sources, verdict) = decide(commits, Some(&lookup));
        assert_eq!(verdict, Verdict::Undeclared);
        let message = failure_message(&verdict, &sources);
        assert!(
            message.contains("commit messages abc..HEAD: no contract decision"),
            "{message}"
        );
        assert!(
            message.contains("PR #9 body (associated with HEAD abc): no contract decision"),
            "{message}"
        );
    }

    /// Offline, unauthenticated, or not on GitHub: the lookup cannot see the
    /// PR. That is a failure with its cause, never a pass by default.
    #[test]
    fn an_unavailable_lookup_fails_with_its_cause() {
        let commits = vec![source("commit messages abc..HEAD", "fix: thing\n")];
        let lookup = || {
            vec![DecisionSource {
                label: "pull requests associated with HEAD abc".to_string(),
                text: Err("could not run `gh` (No such file or directory)".to_string()),
            }]
        };
        let (sources, verdict) = decide(commits, Some(&lookup));
        assert_eq!(verdict, Verdict::Undeclared);
        let message = failure_message(&verdict, &sources);
        assert!(
            message.contains(
                "pull requests associated with HEAD abc: unavailable — could not run `gh`"
            ),
            "{message}"
        );
    }

    /// A broker submission whose commits declare the decision never reaches
    /// the network.
    #[test]
    fn the_lookup_runs_only_when_the_other_sources_do_not_pass() {
        let called = std::cell::Cell::new(false);
        let lookup = || {
            called.set(true);
            Vec::new()
        };
        let commits = vec![source(
            "commit messages",
            "Contract decision: soft-retire\n",
        )];
        let (_, verdict) = decide(commits, Some(&lookup));
        assert!(matches!(verdict, Verdict::Declared { .. }));
        assert!(!called.get());
    }

    /// An unjustified `none` in the commits is not final: the PR body may
    /// carry a more restrictive label, as it would if both were one text.
    #[test]
    fn an_unjustified_none_still_consults_the_pull_request() {
        let commits = vec![source("commit messages", "Contract decision: none\n")];
        let lookup = || vec![source("PR #3 body", "- [x] **hard-delete**\n")];
        let (_, verdict) = decide(commits, Some(&lookup));
        assert!(matches!(
            verdict,
            Verdict::Declared {
                decision: Decision::HardDelete,
                ..
            }
        ));
    }

    #[test]
    fn associated_pull_requests_reads_numbers_and_bodies() {
        let json = r#"[{"number":514,"body":"Contract decision: introduce"},
                       {"number":515,"body":null}]"#;
        assert_eq!(
            associated_pull_requests(json).unwrap(),
            vec![
                (514, "Contract decision: introduce".to_string()),
                (515, String::new())
            ]
        );
        assert!(associated_pull_requests(r#"{"message":"Not Found"}"#).is_err());
    }

    #[test]
    fn current_text_consumers_have_no_executable_python_guidance() {
        let root = repo_relative(".");
        assert!(find_text_consumer_violations(&text_consumer_checks(&root)).is_empty());
    }

    /// Resolve a path relative to the monorepo root from the crate dir.
    fn repo_relative(relative: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(5)
            .expect("monorepo root above crates/<crate>/rust/packages/aethyme")
            .join(relative)
    }
}
