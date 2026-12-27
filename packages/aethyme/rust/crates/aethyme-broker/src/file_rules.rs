//! `[review.file_rules]`: how many functions and lines a code file may hold.
//!
//! On by default in every repository. Two rules, measured on the change's
//! committed code files against their merge base with the default branch:
//!
//! - **Functions per file** (default at most 4, `error`): a ratchet. A changed
//!   file blocks when it holds more functions than the limit *and* it is new
//!   in the change or holds more than it did at the base. A file that was
//!   already over the limit and did not grow is grandfathered.
//! - **Lines per file** (default 400, `warning`): a file new in the change, or
//!   one whose code lines grew, over the limit is reported as possibly too
//!   long. In `error` mode it blocks.
//!
//! Only a measured violation refuses. An invalid table warns and falls back to
//! defaults key by key; a change that cannot be measured (no merge base, a Git
//! failure) is reported unmeasured and not enforced; a file over 1 MiB is
//! skipped with a notice. The base is the stacked parent's remote branch for a
//! stacked session, otherwise the default branch's tracking ref.
//!
//! Functions are what `aethyme quality code-shape` counts as callables:
//! top-level functions, functions assigned to top-level variables (React
//! components included) and methods declared directly in top-level classes.
//! Nested callbacks and inner helpers are not counted. Lines are its
//! `source_lines`: lines holding code, so blank and comment-only lines do not
//! count.
//!
//! Only the languages that measurement supports are checked (`.ts`, `.tsx`,
//! `.js`, `.jsx`, `.mjs`, `.cjs`, `.py`). Rust is opt-in: `rust = true` in the
//! table (or K5) adds `.rs` files, leaving out test-only items. Tests,
//! declaration files, generated and vendored code, fixtures and migrations are
//! excluded by default (see [`default_excluded`]).
//!
//! The bundled grammars can reject valid modern syntax. A file whose syntax
//! tree has errors is measured from its well-formed top-level nodes and marked
//! partial; a partial measurement warns ("function count may be low") and never
//! blocks, because a count that may be low cannot prove a violation either way.

use crate::review_trigger::path_matches;
use serde::{Deserialize, Serialize};
use std::io::Write as _;
use std::path::Path;
use std::process::Stdio;

mod blobs;
mod defaults;
mod evaluate;
mod excluded;
mod measure;
mod messages;
mod policy;
mod push;
mod rust;
mod session;

use blobs::git_text;
use blobs::measure_source;
#[cfg(test)]
use blobs::parse_batch;
use blobs::read_blobs;
use defaults::default_functions_level;
use defaults::default_lines_level;
use defaults::default_max_functions;
use defaults::default_max_lines;
pub use evaluate::evaluate;
use excluded::classification_excludes;
pub use excluded::default_excluded;
pub use measure::measure_change;
use measure::record_outcome;
pub(crate) use push::check;
pub(crate) use push::enforce_before_push;
#[cfg(test)]
use session::stacked_compare_ref;

/// The default function limit per code file.
pub const DEFAULT_MAX_FUNCTIONS: u64 = 4;

/// The default line limit per code file, in code lines.
pub const DEFAULT_MAX_LINES: u64 = 400;

/// The config table, as written in `.aethyme/config.toml`.
pub const FILE_RULES_TABLE: &str = "[review.file_rules]";

/// How a rule of `[review.file_rules]` reports a file over its limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FileRuleLevel {
    /// Refuse `broker push` and `broker submit` (ratchet).
    Error,
    /// Report the file; never refuse.
    Warning,
    /// Do not measure.
    Off,
}

/// `[review.file_rules]`, with its documented defaults when absent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileRulesPolicy {
    #[serde(default = "default_max_functions")]
    pub max_functions: u64,
    #[serde(default = "default_functions_level")]
    pub functions_level: FileRuleLevel,
    #[serde(default = "default_max_lines")]
    pub max_lines: u64,
    #[serde(default = "default_lines_level")]
    pub lines_level: FileRuleLevel,
    /// Also measure Rust files. Off unless the repository asks.
    #[serde(default)]
    pub rust: bool,
    /// Extra paths to leave out, in `[review]` path-glob syntax.
    #[serde(default)]
    pub exclude_paths: Vec<String>,
    /// `[review.classification] exclude_paths`, also left out.
    #[serde(skip)]
    pub classification_excludes: Vec<String>,
    /// Whether the repository wrote the table.
    #[serde(skip)]
    pub configured: bool,
}

/// Directories whose files are never checked: tests, generated and vendored
/// code, build output, fixtures and migrations.
const EXCLUDED_DIRECTORIES: &[&str] = &[
    "__tests__",
    "__mocks__",
    "mocks",
    "__snapshots__",
    "tests",
    "test",
    "spec",
    "e2e",
    "generated",
    "vendor",
    "third_party",
    "node_modules",
    "dist",
    "build",
    "out",
    ".next",
    "coverage",
    "fixtures",
    "__fixtures__",
    "migrations",
];

/// Which rule a finding is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum FileRule {
    Functions,
    Lines,
}

/// One file over a limit, or one that could not be fully measured.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FileRuleFinding {
    pub path: String,
    /// The path at the base when the change renamed the file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old_path: Option<String>,
    pub rule: FileRule,
    /// `error` refuses; `warning` reports.
    pub severity: FileRuleLevel,
    /// The count at the merge base; `None` for a file new in the change.
    pub base: Option<u64>,
    pub head: u64,
    pub limit: u64,
    /// The syntax tree had errors: the counts may be low.
    pub partial: bool,
}

/// What `[review.file_rules]` found in one change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FileRuleReport {
    pub max_functions: u64,
    pub functions_level: FileRuleLevel,
    pub max_lines: u64,
    pub lines_level: FileRuleLevel,
    /// Whether the repository wrote `[review.file_rules]`.
    pub configured: bool,
    /// The merge base the change was measured against.
    pub base: String,
    pub head: String,
    /// Code files the rules measured.
    pub files_checked: u64,
    /// Changed files left out: unsupported language or excluded path.
    pub files_skipped: u64,
    /// Files whose syntax tree had errors.
    pub files_partial: u64,
    /// True when any finding has severity `error`.
    pub blocked: bool,
    /// False when the change could not be measured (no merge base, a Git
    /// failure): nothing was enforced, and `notices` says why.
    pub measured: bool,
    pub findings: Vec<FileRuleFinding>,
    /// Warnings not about one rule: an invalid table, a change that could not
    /// be measured, a file too large to measure.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notices: Vec<String>,
}

/// One side of a changed file, as measured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileMeasure {
    pub functions: u64,
    pub lines: u64,
    pub partial: bool,
}

/// A changed code file: its measurement at the head and, unless it is new, at
/// the base.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileSample {
    pub path: String,
    pub old_path: Option<String>,
    pub base: Option<FileMeasure>,
    pub head: FileMeasure,
}

/// Files larger than this at the head are skipped with a notice: minified or
/// generated code the default excludes missed, not worth parsing per push.
const MAX_MEASURED_BYTES: usize = 1024 * 1024;

/// Rename detection: a moved file that kept at least 30% of its content keeps
/// its base.
const RENAME_SIMILARITY: &str = "-M30%";

/// High enough that a large refactor still detects its renames.
const RENAME_LIMIT: &str = "diff.renameLimit=20000";

#[cfg(test)]
mod tests {
    use super::*;

    fn measured(functions: u64, lines: u64) -> FileMeasure {
        FileMeasure {
            functions,
            lines,
            partial: false,
        }
    }

    fn sample(base: Option<FileMeasure>, head: FileMeasure) -> FileSample {
        FileSample {
            path: "src/a.ts".into(),
            old_path: None,
            base,
            head,
        }
    }

    fn judge(policy: &FileRulesPolicy, sample: FileSample) -> Vec<(FileRule, FileRuleLevel)> {
        evaluate(policy, &[sample])
            .into_iter()
            .map(|finding| (finding.rule, finding.severity))
            .collect()
    }

    #[test]
    fn a_grandfathered_file_that_did_not_grow_passes() {
        let policy = FileRulesPolicy::default();
        assert!(judge(&policy, sample(Some(measured(9, 10)), measured(9, 10))).is_empty());
    }

    #[test]
    fn a_new_file_over_the_limit_blocks() {
        let policy = FileRulesPolicy::default();
        assert_eq!(
            judge(&policy, sample(None, measured(5, 10))),
            [(FileRule::Functions, FileRuleLevel::Error)]
        );
        assert!(judge(&policy, sample(None, measured(4, 10))).is_empty());
    }

    #[test]
    fn growing_over_the_limit_or_crossing_it_blocks() {
        let policy = FileRulesPolicy::default();
        for (base, head) in [(5, 6), (4, 5)] {
            assert_eq!(
                judge(
                    &policy,
                    sample(Some(measured(base, 10)), measured(head, 10))
                ),
                [(FileRule::Functions, FileRuleLevel::Error)],
                "{base} -> {head}"
            );
        }
    }

    #[test]
    fn shrinking_an_oversized_file_passes() {
        let policy = FileRulesPolicy::default();
        assert!(judge(&policy, sample(Some(measured(6, 10)), measured(5, 10))).is_empty());
    }

    #[test]
    fn a_long_file_warns_and_never_blocks_by_default() {
        let policy = FileRulesPolicy::default();
        assert_eq!(
            judge(&policy, sample(None, measured(1, 401))),
            [(FileRule::Lines, FileRuleLevel::Warning)]
        );
        assert!(judge(&policy, sample(None, measured(1, 400))).is_empty());
        // Error mode applies the ratchet to lines too.
        let strict = FileRulesPolicy {
            lines_level: FileRuleLevel::Error,
            ..FileRulesPolicy::default()
        };
        assert_eq!(
            judge(&strict, sample(Some(measured(1, 500)), measured(1, 501))),
            [(FileRule::Lines, FileRuleLevel::Error)]
        );
        // A long file that did not grow is grandfathered, warning included.
        assert!(judge(&strict, sample(Some(measured(1, 500)), measured(1, 500))).is_empty());
        assert!(judge(&policy, sample(Some(measured(1, 500)), measured(1, 499))).is_empty());
        assert_eq!(
            judge(&policy, sample(Some(measured(1, 500)), measured(1, 501))),
            [(FileRule::Lines, FileRuleLevel::Warning)]
        );
    }

    #[test]
    fn a_partial_measurement_warns_instead_of_blocking() {
        let policy = FileRulesPolicy::default();
        let partial = FileMeasure {
            partial: true,
            ..measured(7, 10)
        };
        let findings = evaluate(&policy, &[sample(None, partial)]);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].severity, FileRuleLevel::Warning);
        assert!(findings[0].partial);
        // A partial base cannot prove growth either.
        assert_eq!(
            judge(&policy, sample(Some(partial), measured(8, 10))),
            [(FileRule::Functions, FileRuleLevel::Warning)]
        );
        // A partial file that did not grow is not reported on every push.
        assert!(judge(&policy, sample(Some(partial), partial)).is_empty());
        let grown = FileMeasure {
            lines: 11,
            ..partial
        };
        assert_eq!(
            judge(&policy, sample(Some(partial), grown)),
            [(FileRule::Functions, FileRuleLevel::Warning)]
        );
    }

    #[test]
    fn off_levels_report_nothing() {
        let policy = FileRulesPolicy {
            functions_level: FileRuleLevel::Off,
            lines_level: FileRuleLevel::Off,
            ..FileRulesPolicy::default()
        };
        assert!(policy.is_off());
        assert!(judge(&policy, sample(None, measured(50, 5000))).is_empty());
        let warn = FileRulesPolicy {
            functions_level: FileRuleLevel::Warning,
            ..FileRulesPolicy::default()
        };
        assert_eq!(
            judge(&warn, sample(None, measured(5, 10))),
            [(FileRule::Functions, FileRuleLevel::Warning)]
        );
    }

    #[test]
    fn tests_declarations_generated_and_unsupported_files_are_excluded() {
        let policy = FileRulesPolicy::default();
        assert_eq!(policy.applies_to("src/lib.rs"), rust::enabled(false));
        for path in [
            "src/a.test.ts",
            "src/a.spec.tsx",
            "src/__tests__/a.ts",
            "tests/a.py",
            "pkg/test_a.py",
            "pkg/a_test.py",
            "src/types.d.ts",
            "src/generated/api.ts",
            "src/api.generated.ts",
            "vendor/lib.js",
            "web/node_modules/x/index.js",
            "web/dist/app.js",
            "db/migrations/0001.py",
            "e2e/login.ts",
            "fixtures/sample.js",
            "src/tests.rs",
            "README.md",
            "web/app.min.js",
            "src/Button.stories.tsx",
            "src/api.mock.ts",
            "src/mocks/server.ts",
            "src/__snapshots__/a.ts",
            "spec/models/user.js",
            "coverage/lcov-report/prettify.js",
            "web/.next/server/app.js",
            "web/out/index.js",
            "proto/user_pb2.py",
            "proto/user_pb2_grpc.py",
        ] {
            assert!(!policy.applies_to(path), "{path}");
        }
        for path in ["src/a.ts", "app/view.tsx", "pkg/module.py", "lib/x.mjs"] {
            assert!(policy.applies_to(path), "{path}");
        }
    }

    #[test]
    fn absent_config_is_the_documented_default() {
        assert_eq!(
            FileRulesPolicy::from_config_text(None),
            (FileRulesPolicy::default(), None)
        );
        let (policy, warning) =
            FileRulesPolicy::from_config_text(Some("[delivery]\npush_session_branches = true\n"));
        assert_eq!(warning, None);
        assert_eq!(policy.max_functions, 4);
        assert_eq!(policy.functions_level, FileRuleLevel::Error);
        assert_eq!(policy.max_lines, 400);
        assert_eq!(policy.lines_level, FileRuleLevel::Warning);
        assert!(!policy.configured);
    }

    #[test]
    fn configured_values_and_excludes_are_read() {
        let policy = FileRulesPolicy::parse_strict(Some(
            "[review.file_rules]\nmax_functions = 6\nfunctions_level = \"warning\"\n\
             max_lines = 250\nlines_level = \"off\"\nexclude_paths = [\"legacy/**\"]\n\
             [review.classification]\nexclude_paths = [\"scripts/**\"]\n",
        ))
        .unwrap();
        assert!(policy.configured);
        assert_eq!(policy.max_functions, 6);
        assert_eq!(policy.functions_level, FileRuleLevel::Warning);
        assert_eq!(policy.max_lines, 250);
        assert_eq!(policy.lines_level, FileRuleLevel::Off);
        assert!(!policy.applies_to("legacy/a.ts"));
        assert!(!policy.applies_to("scripts/a.py"));
        assert!(policy.applies_to("src/a.ts"));
    }

    #[test]
    fn unknown_keys_and_invalid_values_fail_loudly() {
        for config in [
            "[review.file_rules]\nmax_function = 4\n",
            "[review.file_rules]\nfunctions_level = \"block\"\n",
            "[review.file_rules]\nmax_functions = 0\n",
            "[review.file_rules]\nmax_lines = -1\n",
        ] {
            let error = FileRulesPolicy::parse_strict(Some(config)).unwrap_err();
            assert!(error.contains("[review.file_rules]"), "{config}: {error}");
            // Applied, the same table warns loudly and never refuses.
            let (_, warning) = FileRulesPolicy::from_config_text(Some(config));
            let warning = warning.expect("an invalid table warns");
            assert!(
                warning.contains("[review.file_rules]"),
                "{config}: {warning}"
            );
        }
    }

    #[test]
    fn an_invalid_table_keeps_its_valid_keys_and_defaults_the_rest() {
        let (policy, warning) = FileRulesPolicy::from_config_text(Some(
            "[review.file_rules]\nfunctions_level = \"off\"\nmax_lines = 0\nmax_function = 9\n",
        ));
        assert!(warning.unwrap().contains("unknown field"));
        assert_eq!(policy.functions_level, FileRuleLevel::Off);
        assert_eq!(policy.max_lines, DEFAULT_MAX_LINES);
        assert_eq!(policy.max_functions, DEFAULT_MAX_FUNCTIONS);
        assert!(policy.configured);
        let (policy, warning) = FileRulesPolicy::from_config_text(Some("[review\n"));
        assert!(warning.is_some());
        assert_eq!(policy, FileRulesPolicy::default());
    }

    #[test]
    fn a_stacked_session_is_measured_from_its_published_parent() {
        let default = crate::session_push::TrackedDefault {
            remote: "origin".into(),
            branch: "main".into(),
            tracking_ref: "refs/remotes/origin/main".into(),
            commit: "c".into(),
        };
        let all = |_: &str| true;
        assert_eq!(
            stacked_compare_ref(Some("agent/parent".into()), &default, all),
            "refs/remotes/origin/agent/parent"
        );
        assert_eq!(
            stacked_compare_ref(None, &default, all),
            "refs/remotes/origin/main"
        );
        assert_eq!(
            stacked_compare_ref(Some("main".into()), &default, all),
            "refs/remotes/origin/main"
        );
        // An unpublished parent has no remote ref: the default branch.
        assert_eq!(
            stacked_compare_ref(Some("agent/parent".into()), &default, |_| false),
            "refs/remotes/origin/main"
        );
    }

    #[test]
    fn an_unmeasured_change_never_blocks_and_says_why() {
        let report = FileRuleReport::unmeasured(&FileRulesPolicy::default(), "h", "no merge base");
        assert!(!report.blocked && !report.measured);
        let lines = report.warning_lines();
        assert!(lines[0].contains("could not measure [review.file_rules] (no merge base)"));
        assert!(lines[0].contains("not enforced"), "{lines:?}");
        // The push check fails open on a change Git cannot measure.
        let none = std::path::Path::new("/nonexistent-file-rules-root");
        let report = enforce_before_push(none, "main", "HEAD", None)
            .expect("an unmeasurable change is not refused")
            .expect("rules are on by default");
        assert!(!report.measured);
    }

    #[test]
    fn messages_name_each_file_its_counts_and_the_table() {
        let report = FileRuleReport {
            max_functions: 4,
            functions_level: FileRuleLevel::Error,
            max_lines: 400,
            lines_level: FileRuleLevel::Warning,
            configured: false,
            base: "b".into(),
            head: "h".into(),
            files_checked: 2,
            files_skipped: 0,
            files_partial: 0,
            blocked: true,
            measured: true,
            notices: Vec::new(),
            findings: evaluate(
                &FileRulesPolicy::default(),
                &[
                    sample(None, measured(5, 10)),
                    FileSample {
                        path: "src/b.ts".into(),
                        old_path: None,
                        base: Some(measured(5, 10)),
                        head: measured(6, 420),
                    },
                ],
            ),
        };
        let refusal = report.refusal_message();
        assert!(
            refusal.contains("src/a.ts: new file, 5 functions (limit 4)"),
            "{refusal}"
        );
        assert!(
            refusal.contains("src/b.ts: 5 -> 6 functions (limit 4)"),
            "{refusal}"
        );
        assert!(refusal.contains("at most 4 functions"), "{refusal}");
        assert!(refusal.contains("[review.file_rules]"), "{refusal}");
        let warnings = report.warning_lines();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("src/b.ts has 420 code lines"),
            "{warnings:?}"
        );
    }

    #[test]
    fn a_base_over_the_size_cap_is_partial() {
        let big = vec![b'x'; MAX_MEASURED_BYTES + 1];
        assert!(measure_source("a.js", &big, false).partial);
        assert!(!measure_source("a.js", b"function a() {}\n", false).partial);
    }

    #[test]
    fn batch_output_parses_blobs_and_missing_objects() {
        let stdout = b"abc blob 3\nx()\nHEAD:gone missing\ndef tree 0\n\n";
        let blobs = parse_batch(stdout, 3).unwrap();
        assert_eq!(blobs, vec![Some(b"x()".to_vec()), None, None]);
        assert!(parse_batch(b"abc blob 9\nshort\n", 1).is_err());
    }
}
