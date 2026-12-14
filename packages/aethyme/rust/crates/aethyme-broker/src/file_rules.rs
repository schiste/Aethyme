//! `[review.file_rules]`: how many functions and lines a code file may hold.
//!
//! On by default in every repository. Two rules, measured on the change's
//! committed code files against their merge base with the default branch:
//!
//! - **Functions per file** (default at most 4, `error`): a ratchet. A changed
//!   file blocks when it holds more functions than the limit *and* it is new
//!   in the change or holds more than it did at the base. A file that was
//!   already over the limit and did not grow is grandfathered.
//! - **Lines per file** (default 400, `warning`): a changed file with more code
//!   lines than the limit is reported as possibly too long. In `error` mode the
//!   same ratchet as for functions applies.
//!
//! Functions are what `aethyme quality code-shape` counts as callables:
//! top-level functions, functions assigned to top-level variables (React
//! components included) and methods declared directly in top-level classes.
//! Nested callbacks and inner helpers are not counted. Lines are its
//! `source_lines`: lines holding code, so blank and comment-only lines do not
//! count.
//!
//! Only the languages that measurement supports are checked (`.ts`, `.tsx`,
//! `.js`, `.jsx`, `.mjs`, `.cjs`, `.py`); every other file is skipped. Tests,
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
            exclude_paths: Vec::new(),
            classification_excludes: Vec::new(),
            configured: false,
        }
    }
}

impl FileRulesPolicy {
    /// Parse the policy out of a whole `.aethyme/config.toml`; no file or no
    /// table is the default. An unknown key or invalid value is an error.
    pub fn from_config_text(text: Option<&str>) -> Result<Self, String> {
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
        policy.classification_excludes = review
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
            .unwrap_or_default();
        Ok(policy)
    }

    /// Whether neither rule measures anything.
    pub fn is_off(&self) -> bool {
        self.functions_level == FileRuleLevel::Off && self.lines_level == FileRuleLevel::Off
    }

    /// Whether `path` is checked: a supported language, not excluded.
    pub fn applies_to(&self, path: &str) -> bool {
        aethyme_quality::code_shape_scan::is_supported(Path::new(path))
            && !default_excluded(path)
            && !self
                .exclude_paths
                .iter()
                .chain(&self.classification_excludes)
                .any(|pattern| path_matches(pattern, path))
    }
}

/// Directories whose files are never checked: tests, generated and vendored
/// code, build output, fixtures and migrations.
const EXCLUDED_DIRECTORIES: &[&str] = &[
    "__tests__",
    "__mocks__",
    "tests",
    "test",
    "e2e",
    "generated",
    "vendor",
    "third_party",
    "node_modules",
    "dist",
    "build",
    "fixtures",
    "__fixtures__",
    "migrations",
];

/// Whether a path is left out by default: in an [`EXCLUDED_DIRECTORIES`]
/// directory, a test file (`*.test.*`, `*.spec.*`, Python `test_*.py`,
/// `*_test.py`, `conftest.py`), a declaration file (`*.d.ts` and its module
/// twins) or a generated one (`*.generated.*`).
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
    [".test.", ".spec.", ".generated."]
        .iter()
        .any(|marker| name.contains(marker))
        || [".d.ts", ".d.mts", ".d.cts"]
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
    pub findings: Vec<FileRuleFinding>,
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
        if policy.functions_level != FileRuleLevel::Off {
            let base = sample.base.map(|base| base.functions);
            let head = sample.head.functions;
            let grew = base.is_none_or(|base| head > base);
            let violates = head > policy.max_functions && grew;
            if sample.head.partial || (violates && base_partial) {
                // A count that may be low proves nothing: warn, never block.
                findings.push(finding(
                    FileRule::Functions,
                    FileRuleLevel::Warning,
                    base,
                    head,
                    policy.max_functions,
                    true,
                ));
            } else if violates {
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
        if policy.lines_level != FileRuleLevel::Off && sample.head.lines > policy.max_lines {
            let base = sample.base.map(|base| base.lines);
            let grew = base.is_none_or(|base| sample.head.lines > base);
            let severity = if policy.lines_level == FileRuleLevel::Error
                && grew
                && !sample.head.partial
                && !base_partial
            {
                FileRuleLevel::Error
            } else {
                FileRuleLevel::Warning
            };
            findings.push(finding(
                FileRule::Lines,
                severity,
                base,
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
        self.findings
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
            })
            .collect()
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
        let numstat = git_text(
            root,
            &["diff", "--numstat", "-z", "-M", &format!("{base}..{head}")],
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
    {
        let _span = crate::phase_telemetry::span("file_rules_parse");
        for (file, pair) in checked.iter().zip(blobs.chunks(2)) {
            // Missing at the head: the change deleted it.
            let Some(head_source) = &pair[0] else {
                continue;
            };
            let old = file.old_path.as_deref().unwrap_or(&file.path);
            samples.push(FileSample {
                path: file.path.clone(),
                old_path: file.old_path.clone(),
                base: pair[1].as_ref().map(|source| measure_source(old, source)),
                head: measure_source(&file.path, head_source),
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
        files_skipped: skipped.len() as u64,
        files_partial: samples.iter().filter(|s| s.head.partial).count() as u64,
        blocked: findings.iter().any(|f| f.severity == FileRuleLevel::Error),
        findings,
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
        }),
    );
}

/// Measure one file's text. A file the parser cannot measure at all counts as
/// a partial zero, which warns and never blocks.
fn measure_source(path: &str, source: &[u8]) -> FileMeasure {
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
        .map_err(|error| format!("could not run git {}: {error}", args[0]))?;
    if !output.status.success() {
        return Err(format!(
            "git {} exited with {}: {}",
            args[0],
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
    /// `[review.file_rules]` for a session's committed branch, against its
    /// merge base with the default branch's tracking ref, under the policy the
    /// default branch holds. `Ok(None)` when there is no trusted default
    /// branch or both rules are off.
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
        let policy = FileRulesPolicy::from_config_text(text.as_deref())?;
        if policy.is_off() {
            return Ok(None);
        }
        let (head, _) = self
            .session_push_tips(&session, Some(&default))
            .map_err(|error| error.to_string())?;
        measure_change(self.main_root(), &default.tracking_ref, &head, &policy).map(Some)
    }
}

/// The check `broker push` runs before anything is pushed. `Err` is the
/// refusal reason; `Ok(None)` when both rules are off.
pub(crate) fn enforce_before_push(
    root: &Path,
    base_ref: &str,
    head: &str,
    policy_text: Option<&str>,
) -> Result<Option<FileRuleReport>, String> {
    let policy = FileRulesPolicy::from_config_text(policy_text)
        .map_err(|error| format!("{error}; nothing was pushed"))?;
    if policy.is_off() {
        return Ok(None);
    }
    let blocks = policy.functions_level == FileRuleLevel::Error
        || policy.lines_level == FileRuleLevel::Error;
    match measure_change(root, base_ref, head, &policy) {
        Ok(report) if report.blocked => {
            Err(format!("{}\nNothing was pushed.", report.refusal_message()))
        }
        Ok(report) => Ok(Some(report)),
        Err(error) if blocks => Err(format!(
            "could not measure {FILE_RULES_TABLE} in error mode: {error}; nothing was pushed"
        )),
        Err(_) => Ok(None),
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
        assert_eq!(
            judge(&strict, sample(Some(measured(1, 500)), measured(1, 500))),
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
            "src/lib.rs",
            "README.md",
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
            FileRulesPolicy::from_config_text(None).unwrap(),
            FileRulesPolicy::default()
        );
        let policy =
            FileRulesPolicy::from_config_text(Some("[delivery]\npush_session_branches = true\n"))
                .unwrap();
        assert_eq!(policy.max_functions, 4);
        assert_eq!(policy.functions_level, FileRuleLevel::Error);
        assert_eq!(policy.max_lines, 400);
        assert_eq!(policy.lines_level, FileRuleLevel::Warning);
        assert!(!policy.configured);
    }

    #[test]
    fn configured_values_and_excludes_are_read() {
        let policy = FileRulesPolicy::from_config_text(Some(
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
            let error = FileRulesPolicy::from_config_text(Some(config)).unwrap_err();
            assert!(error.contains("[review.file_rules]"), "{config}: {error}");
        }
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
    fn batch_output_parses_blobs_and_missing_objects() {
        let stdout = b"abc blob 3\nx()\nHEAD:gone missing\ndef tree 0\n\n";
        let blobs = parse_batch(stdout, 3).unwrap();
        assert_eq!(blobs, vec![Some(b"x()".to_vec()), None, None]);
        assert!(parse_batch(b"abc blob 9\nshort\n", 1).is_err());
    }
}
