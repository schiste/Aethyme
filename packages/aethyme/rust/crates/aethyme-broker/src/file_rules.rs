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

use std::io::Write as _;
use std::path::Path;
use std::process::Stdio;

use serde::{Deserialize, Serialize};

use crate::review_trigger::path_matches;

mod rust;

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

fn default_max_functions() -> u64 {
    DEFAULT_MAX_FUNCTIONS
}
fn default_functions_level() -> FileRuleLevel {
    FileRuleLevel::Error
}
fn default_max_lines() -> u64 {
    DEFAULT_MAX_LINES
}
fn default_lines_level() -> FileRuleLevel {
    FileRuleLevel::Warning
}

impl Default for FileRulesPolicy {
    fn default() -> Self {
        Self {
            max_functions: DEFAULT_MAX_FUNCTIONS,
            functions_level: FileRuleLevel::Error,
            max_lines: DEFAULT_MAX_LINES,
            lines_level: FileRuleLevel::Warning,
            rust: false,
            exclude_paths: Vec::new(),
            classification_excludes: Vec::new(),
            configured: false,
        }
    }
}

impl FileRulesPolicy {
    /// Parse the policy out of a whole `.aethyme/config.toml`, strictly: no
    /// file or no table is the default; an unknown key or invalid value is an
    /// error.
    pub fn parse_strict(text: Option<&str>) -> Result<Self, String> {
        let Some(text) = text else {
            return Ok(Self::default());
        };
        let value: toml::Value = text
            .parse()
            .map_err(|error| format!("invalid .aethyme/config.toml: {error}"))?;
        let review = value.get("review");
        let mut policy = match review.and_then(|review| review.get("file_rules")) {
            Some(table) => {
                let mut policy: Self = table.clone().try_into().map_err(|error| {
                    format!("invalid {FILE_RULES_TABLE} in .aethyme/config.toml: {error}")
                })?;
                policy.configured = true;
                policy
            }
            None => Self::default(),
        };
        if policy.max_functions == 0 || policy.max_lines == 0 {
            return Err(format!(
                "invalid {FILE_RULES_TABLE} in .aethyme/config.toml: max_functions and \
                 max_lines must be above zero"
            ));
        }
        policy.classification_excludes = classification_excludes(review);
        Ok(policy)
    }

    /// The policy `broker push` and `broker submit` apply. The policy is read
    /// from the default branch, so refusing on an invalid table would refuse
    /// every push, including the one that fixes it. An invalid table is a
    /// loud warning instead: every key that parses keeps its value, every key
    /// that does not (and every unknown key) falls back to its default, and
    /// the warning names the parse error.
    pub fn from_config_text(text: Option<&str>) -> (Self, Option<String>) {
        let error = match Self::parse_strict(text) {
            Ok(policy) => return (policy, None),
            Err(error) => error,
        };
        let value: Option<toml::Value> = text.and_then(|text| text.parse().ok());
        let review = value.as_ref().and_then(|value| value.get("review"));
        let table = review.and_then(|review| review.get("file_rules"));
        let mut policy = Self {
            configured: table.is_some(),
            classification_excludes: classification_excludes(review),
            ..Self::default()
        };
        let get = |key: &str| table.and_then(|table| table.get(key)).cloned();
        let limit = |key: &str| {
            get(key)
                .and_then(|value| value.as_integer())
                .and_then(|value| u64::try_from(value).ok())
                .filter(|value| *value > 0)
        };
        let level = |key: &str| get(key).and_then(|value| value.try_into::<FileRuleLevel>().ok());
        if let Some(value) = limit("max_functions") {
            policy.max_functions = value;
        }
        if let Some(value) = limit("max_lines") {
            policy.max_lines = value;
        }
        if let Some(value) = level("functions_level") {
            policy.functions_level = value;
        }
        if let Some(value) = level("lines_level") {
            policy.lines_level = value;
        }
        if let Some(value) = get("rust").and_then(|value| value.as_bool()) {
            policy.rust = value;
        }
        if let Some(paths) = get("exclude_paths").and_then(|value| value.try_into().ok()) {
            policy.exclude_paths = paths;
        }
        (
            policy,
            Some(format!(
                "{error}; keys that could not be read use their defaults until the table is \
                 fixed"
            )),
        )
    }

    /// Whether neither rule measures anything.
    pub fn is_off(&self) -> bool {
        self.functions_level == FileRuleLevel::Off && self.lines_level == FileRuleLevel::Off
    }

    /// Whether `path` is checked: a supported language, not excluded.
    pub fn applies_to(&self, path: &str) -> bool {
        (aethyme_quality::code_shape_scan::is_supported(Path::new(path))
            || (rust::enabled(self.rust) && rust::supported(path)))
            && !default_excluded(path)
            && !self
                .exclude_paths
                .iter()
                .chain(&self.classification_excludes)
                .any(|pattern| path_matches(pattern, path))
    }
}

fn classification_excludes(review: Option<&toml::Value>) -> Vec<String> {
    review
        .and_then(|review| review.get("classification"))
        .and_then(|table| table.get("exclude_paths"))
        .and_then(toml::Value::as_array)
        .map(|paths| {
            paths
                .iter()
                .filter_map(toml::Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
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

/// Whether a path is left out by default: in an [`EXCLUDED_DIRECTORIES`]
/// directory, a test, story or mock file (`*.test.*`, `*.spec.*`,
/// `*.stories.*`, `*.mock.*`, Python `test_*.py`, `*_test.py`,
/// `conftest.py`), a declaration file (`*.d.ts` and its module twins), a
/// minified bundle (`*.min.js`) or generated code (`*.generated.*`, protobuf
/// `*_pb2.py` and `*_pb2_grpc.py`).
pub fn default_excluded(path: &str) -> bool {
    let mut segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let Some(name) = segments.pop() else {
        return true;
    };
    if segments
        .iter()
        .any(|segment| EXCLUDED_DIRECTORIES.contains(segment))
    {
        return true;
    }
    [".test.", ".spec.", ".generated.", ".stories.", ".mock."]
        .iter()
        .any(|marker| name.contains(marker))
        || [
            ".d.ts",
            ".d.mts",
            ".d.cts",
            ".min.js",
            "_pb2.py",
            "_pb2_grpc.py",
        ]
        .iter()
        .any(|suffix| name.ends_with(suffix))
        || (name.ends_with(".py")
            && (name.starts_with("test_") || name.ends_with("_test.py") || name == "conftest.py"))
}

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

/// Judge one change. Pure: the caller measured every file.
pub fn evaluate(policy: &FileRulesPolicy, samples: &[FileSample]) -> Vec<FileRuleFinding> {
    let mut findings = Vec::new();
    for sample in samples {
        let finding = |rule, severity, base: Option<u64>, head, limit, partial| FileRuleFinding {
            path: sample.path.clone(),
            old_path: sample.old_path.clone(),
            rule,
            severity,
            base,
            head,
            limit,
            partial,
        };
        let base_partial = sample.base.is_some_and(|base| base.partial);
        // Only a file that is new or grew is reported at all: a file the
        // change touched but did not enlarge is grandfathered, warnings too.
        let functions_grew = sample
            .base
            .is_none_or(|base| sample.head.functions > base.functions);
        let lines_grew = sample
            .base
            .is_none_or(|base| sample.head.lines > base.lines);
        if policy.functions_level != FileRuleLevel::Off {
            let base = sample.base.map(|base| base.functions);
            let head = sample.head.functions;
            let violates = head > policy.max_functions && functions_grew;
            if sample.head.partial && (functions_grew || lines_grew) {
                // A count that may be low proves nothing: warn, never block.
                findings.push(finding(
                    FileRule::Functions,
                    FileRuleLevel::Warning,
                    base,
                    head,
                    policy.max_functions,
                    true,
                ));
            } else if violates && base_partial {
                findings.push(finding(
                    FileRule::Functions,
                    FileRuleLevel::Warning,
                    base,
                    head,
                    policy.max_functions,
                    true,
                ));
            } else if violates && !sample.head.partial {
                findings.push(finding(
                    FileRule::Functions,
                    policy.functions_level,
                    base,
                    head,
                    policy.max_functions,
                    false,
                ));
            }
        }
        if policy.lines_level != FileRuleLevel::Off
            && sample.head.lines > policy.max_lines
            && lines_grew
        {
            let partial = sample.head.partial || base_partial;
            let severity = if policy.lines_level == FileRuleLevel::Error && !partial {
                FileRuleLevel::Error
            } else {
                FileRuleLevel::Warning
            };
            findings.push(finding(
                FileRule::Lines,
                severity,
                sample.base.map(|base| base.lines),
                sample.head.lines,
                policy.max_lines,
                sample.head.partial,
            ));
        }
    }
    findings
}

impl FileRuleReport {
    fn describe(finding: &FileRuleFinding) -> String {
        let unit = match finding.rule {
            FileRule::Functions => "functions",
            FileRule::Lines => "code lines",
        };
        let counts = match finding.base {
            None => format!("new file, {} {unit}", finding.head),
            Some(base) => format!("{base} -> {} {unit}", finding.head),
        };
        let renamed = finding
            .old_path
            .as_deref()
            .map_or(String::new(), |old| format!(" (renamed from {old})"));
        format!(
            "{}{renamed}: {counts} (limit {})",
            finding.path, finding.limit
        )
    }

    /// Why the change is refused, naming every blocking file.
    pub fn refusal_message(&self) -> String {
        let blocking: Vec<&FileRuleFinding> = self
            .findings
            .iter()
            .filter(|finding| finding.severity == FileRuleLevel::Error)
            .collect();
        let mut message = format!(
            "{} code file(s) exceed the {FILE_RULES_TABLE} limits (max_functions = {}, \
             max_lines = {}), and each is new in this change or grew:",
            blocking.len(),
            self.max_functions,
            self.max_lines
        );
        for finding in blocking {
            message.push_str("\n  - ");
            message.push_str(&Self::describe(finding));
        }
        message.push_str(&format!(
            "\nSplit each file into modules of at most {} functions; a file that was already \
             over the limit only needs to not grow. Functions are top-level functions, \
             function-valued top-level variables and top-level class methods. Configure under \
             {FILE_RULES_TABLE} in .aethyme/config.toml.",
            self.max_functions
        ));
        message
    }

    /// One human line per warning, without a leading `Warning:`.
    pub fn warning_lines(&self) -> Vec<String> {
        let findings = self
            .findings
            .iter()
            .filter(|finding| finding.severity == FileRuleLevel::Warning)
            .map(|finding| match (finding.rule, finding.partial) {
                (FileRule::Functions, true) => format!(
                    "{} could not be fully parsed; function count may be low ({} counted, \
                     limit {}). {FILE_RULES_TABLE} did not block it.",
                    finding.path, finding.head, finding.limit
                ),
                (FileRule::Functions, false) => format!(
                    "{}; split it into modules of at most {} functions ({FILE_RULES_TABLE}).",
                    Self::describe(finding),
                    finding.limit
                ),
                (FileRule::Lines, _) => format!(
                    "{} has {} code lines, over {FILE_RULES_TABLE} max_lines = {}; it may be \
                     too long, consider splitting it.",
                    finding.path, finding.head, finding.limit
                ),
            });
        self.notices.iter().cloned().chain(findings).collect()
    }

    /// A report for a change that could not be measured: nothing enforced.
    pub fn unmeasured(policy: &FileRulesPolicy, head: &str, reason: &str) -> Self {
        Self {
            max_functions: policy.max_functions,
            functions_level: policy.functions_level,
            max_lines: policy.max_lines,
            lines_level: policy.lines_level,
            configured: policy.configured,
            base: String::new(),
            head: head.to_string(),
            files_checked: 0,
            files_skipped: 0,
            files_partial: 0,
            blocked: false,
            measured: false,
            findings: Vec::new(),
            notices: vec![format!(
                "could not measure {FILE_RULES_TABLE} ({reason}); not enforced for this change."
            )],
        }
    }
}

/// Measure the change `merge-base(base_ref, head)..head` in `root`.
pub fn measure_change(
    root: &Path,
    base_ref: &str,
    head: &str,
    policy: &FileRulesPolicy,
) -> Result<FileRuleReport, String> {
    let _span = crate::phase_telemetry::span("file_rules_measure");
    let base = git_text(root, &["merge-base", base_ref, head])?
        .trim()
        .to_string();
    let changed = {
        let _span = crate::phase_telemetry::span("file_rules_diff");
        // A lenient similarity and a high rename limit, so a moved and lightly
        // edited file keeps its base and is not judged as new.
        let numstat = git_text(
            root,
            &[
                "-c",
                RENAME_LIMIT,
                "diff",
                "--numstat",
                "-z",
                RENAME_SIMILARITY,
                &format!("{base}..{head}"),
            ],
        )?;
        crate::parse_numstat_z(&numstat)
    };
    let (checked, skipped): (Vec<_>, Vec<_>) = changed
        .into_iter()
        .partition(|file| policy.applies_to(&file.path) && !file.path.contains('\n'));
    let mut specs = Vec::new();
    for file in &checked {
        let old = file.old_path.as_deref().unwrap_or(&file.path);
        specs.push(format!("{head}:{}", file.path));
        specs.push(format!("{base}:{old}"));
    }
    let blobs = {
        let _span = crate::phase_telemetry::span("file_rules_read");
        read_blobs(root, &specs)?
    };
    let mut samples = Vec::new();
    let mut notices = Vec::new();
    {
        let _span = crate::phase_telemetry::span("file_rules_parse");
        let rust_measured = rust::enabled(policy.rust);
        for (file, pair) in checked.iter().zip(blobs.chunks(2)) {
            // Missing at the head: the change deleted it.
            let Some(head_source) = &pair[0] else {
                continue;
            };
            if head_source.len() > MAX_MEASURED_BYTES {
                notices.push(format!(
                    "{} is over 1 MiB; {FILE_RULES_TABLE} did not measure it.",
                    file.path
                ));
                continue;
            }
            let old = file.old_path.as_deref().unwrap_or(&file.path);
            samples.push(FileSample {
                path: file.path.clone(),
                old_path: file.old_path.clone(),
                base: pair[1]
                    .as_ref()
                    .map(|source| measure_source(old, source, rust_measured)),
                head: measure_source(&file.path, head_source, rust_measured),
            });
        }
    }
    let findings = evaluate(policy, &samples);
    let report = FileRuleReport {
        max_functions: policy.max_functions,
        functions_level: policy.functions_level,
        max_lines: policy.max_lines,
        lines_level: policy.lines_level,
        configured: policy.configured,
        base,
        head: head.to_string(),
        files_checked: samples.len() as u64,
        files_skipped: (skipped.len() + notices.len()) as u64,
        files_partial: samples.iter().filter(|s| s.head.partial).count() as u64,
        blocked: findings.iter().any(|f| f.severity == FileRuleLevel::Error),
        measured: true,
        findings,
        notices,
    };
    record_outcome(&report);
    Ok(report)
}

/// Counters for the command's metric line; no paths.
fn record_outcome(report: &FileRuleReport) {
    let count = |severity| {
        report
            .findings
            .iter()
            .filter(|finding| finding.severity == severity)
            .count()
    };
    crate::phase_telemetry::attach(
        "file_rules",
        serde_json::json!({
            "files_checked": report.files_checked,
            "files_skipped": report.files_skipped,
            "files_partial": report.files_partial,
            "blocked": count(FileRuleLevel::Error),
            "warned": count(FileRuleLevel::Warning),
            "unmeasured": u64::from(!report.measured),
        }),
    );
}

/// Files larger than this at the head are skipped with a notice: minified or
/// generated code the default excludes missed, not worth parsing per push.
const MAX_MEASURED_BYTES: usize = 1024 * 1024;
/// Rename detection: a moved file that kept at least 30% of its content keeps
/// its base.
const RENAME_SIMILARITY: &str = "-M30%";
/// High enough that a large refactor still detects its renames.
const RENAME_LIMIT: &str = "diff.renameLimit=20000";

/// Measure one file's text. A file the parser cannot measure at all counts as
/// a partial zero, which warns and never blocks.
fn measure_source(path: &str, source: &[u8], rust_measured: bool) -> FileMeasure {
    if source.len() > MAX_MEASURED_BYTES {
        // A base too large to measure cannot prove growth: partial.
        return FileMeasure {
            functions: 0,
            lines: 0,
            partial: true,
        };
    }
    // By extension alone: the base of a file renamed out of a test name is
    // measured by the same parser as its head.
    if rust_measured && path.ends_with(".rs") {
        return rust::measure(source);
    }
    let text = String::from_utf8_lossy(source);
    match aethyme_quality::code_shape_scan::measure_tolerant(Path::new(path), &text) {
        Ok(measured) => FileMeasure {
            functions: measured.metrics.callables as u64,
            lines: measured.metrics.source_lines as u64,
            partial: measured.partial,
        },
        Err(_) => FileMeasure {
            functions: 0,
            lines: 0,
            partial: true,
        },
    }
}

fn git_text(root: &Path, args: &[&str]) -> Result<String, String> {
    let output = crate::git::git_command()
        .current_dir(root)
        .args(args)
        .output()
        .map_err(|error| format!("could not run git: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "git {} exited with {}: {}",
            args.iter()
                .find(|arg| !arg.starts_with('-') && !arg.contains('='))
                .unwrap_or(&""),
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Read `<rev>:<path>` objects with one `git cat-file --batch`; `None` for an
/// object that does not exist or is not a blob.
fn read_blobs(root: &Path, specs: &[String]) -> Result<Vec<Option<Vec<u8>>>, String> {
    if specs.is_empty() {
        return Ok(Vec::new());
    }
    let mut child = crate::git::git_command()
        .current_dir(root)
        .args(["cat-file", "--batch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("could not run git cat-file: {error}"))?;
    let input: String = specs.iter().map(|spec| format!("{spec}\n")).collect();
    let mut stdin = child.stdin.take().expect("piped stdin");
    let writer = std::thread::spawn(move || stdin.write_all(input.as_bytes()));
    let output = child
        .wait_with_output()
        .map_err(|error| format!("git cat-file: {error}"))?;
    let written = writer.join().map_err(|_| "git cat-file writer panicked")?;
    written.map_err(|error| format!("git cat-file: {error}"))?;
    if !output.status.success() {
        return Err(format!("git cat-file exited with {}", output.status));
    }
    parse_batch(&output.stdout, specs.len())
}

fn parse_batch(mut stdout: &[u8], expected: usize) -> Result<Vec<Option<Vec<u8>>>, String> {
    let mut blobs = Vec::with_capacity(expected);
    while blobs.len() < expected {
        let newline = stdout
            .iter()
            .position(|byte| *byte == b'\n')
            .ok_or("truncated git cat-file output")?;
        let header = String::from_utf8_lossy(&stdout[..newline]).into_owned();
        stdout = &stdout[newline + 1..];
        let fields: Vec<&str> = header.split(' ').collect();
        let size = match fields.as_slice() {
            [_, kind, size] if matches!(*kind, "blob" | "tree" | "commit" | "tag") => size
                .parse::<usize>()
                .map_err(|_| format!("unreadable git cat-file header {header:?}"))?,
            // `<object> missing` or `<object> ambiguous`.
            _ => {
                blobs.push(None);
                continue;
            }
        };
        if stdout.len() < size + 1 {
            return Err("truncated git cat-file output".into());
        }
        blobs.push((fields[1] == "blob").then(|| stdout[..size].to_vec()));
        stdout = &stdout[size + 1..];
    }
    Ok(blobs)
}

impl crate::Broker {
    /// `[review.file_rules]` for a session's committed branch under the
    /// policy the default branch holds, against [`Self::file_rules_base`].
    /// `Ok(None)` when there is no trusted default branch or both rules are
    /// off. A change that cannot be measured is an unmeasured report, never
    /// an error: only a measured violation refuses.
    pub fn session_file_rules(&self, session_id: i64) -> Result<Option<FileRuleReport>, String> {
        let session = self
            .store_ref()
            .session(session_id)
            .map_err(|error| error.to_string())?;
        let repo = self.repo_handle();
        let Some(default) = crate::session_push::tracked_default(repo) else {
            return Ok(None);
        };
        let text =
            crate::session_push::policy_text(repo, &default).map_err(|error| error.to_string())?;
        let (head, _) = self
            .session_push_tips(&session, Some(&default))
            .map_err(|error| error.to_string())?;
        let base = self.file_rules_base(session_id, &default);
        Ok(check(self.main_root(), &base, &head, text.as_deref()))
    }

    /// The ref a session's change is measured from: its stacked parent's
    /// remote branch when it is stacked on a published parent, else the
    /// default branch's tracking ref -- the base `[review.boundaries]` uses,
    /// so a parent's files are never charged to the child.
    pub(crate) fn file_rules_base(
        &self,
        session_id: i64,
        default: &crate::session_push::TrackedDefault,
    ) -> String {
        stacked_compare_ref(
            self.store_ref()
                .session_stack(session_id)
                .ok()
                .flatten()
                .map(|stack| stack.base_branch),
            default,
            |name| self.repo_handle().resolve_ref(name).is_some(),
        )
    }
}

/// [`crate::Broker::file_rules_base`] without the broker: `base_branch` is
/// the stacked parent's branch, if any.
fn stacked_compare_ref(
    base_branch: Option<String>,
    default: &crate::session_push::TrackedDefault,
    resolves: impl Fn(&str) -> bool,
) -> String {
    base_branch
        .filter(|branch| *branch != default.branch)
        .map(|branch| format!("refs/remotes/{}/{branch}", default.remote))
        .filter(|compare| resolves(compare))
        .unwrap_or_else(|| default.tracking_ref.clone())
}

/// The whole check, as push and submit run it. `None` when both rules are
/// off. Never fails: an invalid table warns and falls back to defaults, and a
/// change that cannot be measured is reported unmeasured.
pub(crate) fn check(
    root: &Path,
    base_ref: &str,
    head: &str,
    policy_text: Option<&str>,
) -> Option<FileRuleReport> {
    let (policy, config_warning) = FileRulesPolicy::from_config_text(policy_text);
    if policy.is_off() {
        return None;
    }
    let mut report = match measure_change(root, base_ref, head, &policy) {
        Ok(report) => report,
        Err(reason) => {
            let report = FileRuleReport::unmeasured(&policy, head, &reason);
            record_outcome(&report);
            report
        }
    };
    if let Some(warning) = config_warning {
        report.notices.insert(0, warning);
    }
    Some(report)
}

/// The check `broker push` runs before anything is pushed. `Err` is the
/// refusal reason, only ever for a measured violation.
pub(crate) fn enforce_before_push(
    root: &Path,
    base_ref: &str,
    head: &str,
    policy_text: Option<&str>,
) -> Result<Option<FileRuleReport>, String> {
    match check(root, base_ref, head, policy_text) {
        Some(report) if report.blocked => {
            Err(format!("{}\nNothing was pushed.", report.refusal_message()))
        }
        report => Ok(report),
    }
}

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
