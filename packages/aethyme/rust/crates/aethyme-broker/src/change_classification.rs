//! How large and how risky a change is, measured from the diff (#584).
//!
//! The review trigger can only see what an author declares (`Risk:`, `Area:`,
//! `Surface:` trailers) and path globs, so no rule can tell a twelve-line typo
//! fix from a four-thousand-line rewrite. This module measures the change and
//! names every signal it found, so a repository can flag large or risky pull
//! requests -- and, through configuration only, attach actions to them.
//!
//! Like the rest of the decision plane it is a pure function of facts the
//! caller gathers: same diff, same configuration, same answer. Nothing here
//! talks to git or the provider.
//!
//! Two rules shape it:
//!
//! - **A declaration can only raise the computed risk.** The `Risk:` trailer is
//!   author-supplied and unverified; the measured risk is the floor.
//! - **Not knowing is not the same as clean.** A signal that could not be read
//!   (the contract scan when no diff text was available) is reported as
//!   unknown, and every consumer that relaxes something on a clean signal must
//!   treat unknown as set.

use crate::review_trigger::{path_matches, risk_rank};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

mod child_run;
mod classify;
mod cleanup;
mod default_policy;
mod defaults;
mod errors;
mod git_input;
mod policy;
mod reaper;
mod signals;
mod size_report;
mod tiers;

use child_run::run_child_with_input;
pub use classify::classify;
use cleanup::join_reader;
use cleanup::join_writer;
use cleanup::terminate_after_error;
use default_policy::default_contract_doc;
use default_policy::default_pr_size;
use default_policy::default_pr_size_level;
use defaults::default_migrations;
use defaults::default_schema_version;
use defaults::default_trivial;
use defaults::default_true;
use errors::add_error_context;
pub use git_input::linguist_generated_paths;
pub use git_input::parse_numstat_z;
pub use size_report::pr_size_report;
pub use size_report::summary_line;
use tiers::matching;

/// Current shape of the `[review.classification]` table.
pub const CHANGE_CLASSIFICATION_SCHEMA_VERSION: u32 = 1;

/// Size boundaries of one tier: a change is within it when both hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SizeBounds {
    pub max_files: u64,
    pub max_changed_lines: u64,
}

/// How Aethyme reports a pull request that exceeds its configured size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum PrSizeLevel {
    /// Report the size after `broker push --pr` succeeds.
    #[default]
    Warning,
    /// Refuse `broker push --pr` before it publishes an oversized change.
    Error,
    /// Suppress the size finding while retaining the `large` classification.
    Off,
}

/// `[review] pr_size` (#239): the size above which a pull request is `large`.
/// Exceeding it warns by default.
pub const DEFAULT_PR_SIZE: SizeBounds = SizeBounds {
    max_files: 14,
    max_changed_lines: 999,
};

/// The configurable `[review] pr_size` table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct PrSizeConfig {
    max_files: u64,
    max_changed_lines: u64,
    #[serde(default)]
    level: PrSizeLevel,
}

/// The largest change still called `trivial`.
pub const DEFAULT_TRIVIAL: SizeBounds = SizeBounds {
    max_files: 3,
    max_changed_lines: 40,
};

/// Lockfiles, excluded from the size by default: they are machine-written and
/// a dependency bump would otherwise read as a large change. They still raise
/// the `dependency_manifest` signal.
const DEFAULT_SIZE_EXCLUDES: &[&str] = &[
    "**/Cargo.lock",
    "**/package-lock.json",
    "**/pnpm-lock.yaml",
    "**/yarn.lock",
    "**/poetry.lock",
    "**/uv.lock",
    "**/go.sum",
    "**/Gemfile.lock",
    "**/composer.lock",
];

/// Paths that change what a build pulls in.
const DEPENDENCY_MANIFESTS: &[&str] = &[
    "**/Cargo.toml",
    "**/Cargo.lock",
    "**/package.json",
    "**/package-lock.json",
    "**/pnpm-lock.yaml",
    "**/pnpm-workspace.yaml",
    "**/yarn.lock",
    "**/pyproject.toml",
    "**/poetry.lock",
    "**/uv.lock",
    "**/requirements*.txt",
    "**/go.mod",
    "**/go.sum",
    "**/Gemfile",
    "**/Gemfile.lock",
    "**/composer.json",
    "**/composer.lock",
    "rust-toolchain.toml",
];

/// Broker policy: a change here alters what gates run or how reviews route.
/// Every format twin is listed (#1223): a policy change written in YAML must
/// route exactly like the TOML one, or YAML support would be a review bypass.
/// `environments.toml` belongs here: its commands run automatically on park,
/// wake and destroy, so changing it is changing executable policy (#1209).
const GATE_POLICY: &[&str] = &[
    ".aethyme/gates.toml",
    ".aethyme/gates.yaml",
    ".aethyme/gates.yml",
    ".aethyme/config.toml",
    ".aethyme/config.yaml",
    ".aethyme/config.yml",
    ".aethyme/environments.toml",
];

const WORKFLOWS: &[&str] = &[".github/workflows/**"];

const DEFAULT_MIGRATIONS: &[&str] = &["**/migrations/**"];

/// The `[review.classification]` table, plus `[review] pr_size`.
///
/// Every list is configuration. The built-in defaults (lockfile excludes,
/// dependency manifests, gate policy, workflows, `**/migrations/**`) are
/// documented, and `sensitive_paths` is empty unless a repository names some.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangeClassificationPolicy {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    /// Paths that make a change risky in this repository.
    #[serde(default)]
    pub sensitive_paths: Vec<String>,
    /// Paths that hold schema or data migrations.
    #[serde(default = "default_migrations")]
    pub migration_paths: Vec<String>,
    /// Extra paths left out of the size, on top of lockfiles and files
    /// `.gitattributes` marks `linguist-generated`.
    #[serde(default)]
    pub exclude_paths: Vec<String>,
    /// Leave lockfiles out of the size (default true).
    #[serde(default = "default_true")]
    pub exclude_lockfiles: bool,
    /// The largest change called `trivial`.
    #[serde(default = "default_trivial")]
    pub trivial: SizeBounds,
    /// Repository-relative path of the cross-process consumer inventory whose
    /// tracked symbols set `contract_surface`. A repository without one has no
    /// tracked symbols, so the signal is clear.
    #[serde(default = "default_contract_doc")]
    pub contract_doc: String,
    /// Whether `contract_doc` was written. A missing default inventory means
    /// nothing is tracked; a missing configured one means the scan cannot run
    /// and the contract signal is unknown.
    #[serde(skip)]
    pub contract_doc_configured: bool,
    /// Filled from `[review] pr_size`, not from this table: the boundary above
    /// which a change is `large`. One definition, shared with the
    /// `broker push --pr` size finding.
    #[serde(skip, default = "default_pr_size")]
    pub pr_size: SizeBounds,
    /// Whether `[review] pr_size` was written, as opposed to defaulted.
    /// Generated guidance only states thresholds a repository chose.
    #[serde(skip)]
    pub pr_size_configured: bool,
    /// Severity from `[review] pr_size.level`.
    #[serde(skip, default = "default_pr_size_level")]
    pub pr_size_level: PrSizeLevel,
    /// `[review.boundaries]`: named path groups a pull request must not mix.
    /// `None` when the repository wrote no such table.
    #[serde(skip)]
    pub boundaries: Option<crate::BoundaryPolicy>,
}

/// Why `[review.classification]` or `[review] pr_size` could not be used.
#[derive(Debug, thiserror::Error)]
pub enum ChangeClassificationError {
    #[error("cannot read {path}: {source}")]
    Read {
        path: String,
        source: std::io::Error,
    },
    #[error("invalid {path}: {source}")]
    Parse {
        path: String,
        source: toml::de::Error,
    },
    /// The configuration is ambiguous (two format twins) or invalid YAML.
    #[error("{0}")]
    Config(Box<aethyme_config::ConfigSourceError>),
    #[error(
        "{path}: review.classification schema_version {found} is newer than this broker \
         understands ({supported}); upgrade aethyme or pin the policy"
    )]
    UnsupportedSchema {
        path: String,
        found: u32,
        supported: u32,
    },
    #[error(
        "{path}: {key} must have max_files and max_changed_lines above zero, and `trivial` \
         must not exceed `[review] pr_size`"
    )]
    InvalidBounds { path: String, key: &'static str },
    #[error("{path}: invalid [review.boundaries]: {message}")]
    Boundaries { path: String, message: String },
}

/// One file of the change, as `git diff --numstat` or the provider reports it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangedFile {
    pub path: String,
    /// The source path of a rename, when the diff reports one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_path: Option<String>,
    /// `None` for a binary file, whose lines cannot be counted.
    pub added: Option<u64>,
    pub deleted: Option<u64>,
}

/// Everything [`classify`] reads, gathered by the caller.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChangeInputs {
    pub files: Vec<ChangedFile>,
    /// Paths the base's `.gitattributes` marks `linguist-generated`, left out
    /// of the size. `None` when the base attributes could not be read: every
    /// file then counts, and the input is reported unknown.
    pub generated: Option<BTreeSet<String>>,
    /// Tracked cross-process symbols the diff touches; `None` when no diff text
    /// was available to scan, which is reported as unknown.
    pub contract_symbols: Option<Vec<String>>,
    /// `None` (the default) when the provider did not say, which is reported
    /// as unknown: a failed lookup must never read as "not a fork".
    pub from_fork: Option<bool>,
    /// `None` (the default) when the provider did not say, reported as unknown.
    pub first_time_contributor: Option<bool>,
    pub authored_by_model: bool,
    /// Whether `files` is the whole change. The provider truncates long file
    /// lists; a partial list cannot clear any path-based signal.
    pub files_complete: bool,
    /// Further paths the change touches that are not size entries -- a
    /// rename's source path, read from the diff -- matched by the path-based
    /// signals so moving a file out of `.github/workflows/` still counts.
    pub extra_signal_paths: Vec<String>,
    /// The highest `Risk:` the commits declared.
    pub declared_risk: Option<String>,
    /// Pull request labels and the `Boundary-Exempt:` trailer, which exempt a
    /// crossing of `[review.boundaries]`.
    pub boundary_evidence: crate::BoundaryEvidence,
}

/// How large the change is, counting only the files that count.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeSize {
    pub files_changed: u64,
    pub lines_added: u64,
    pub lines_deleted: u64,
    /// `lines_added + lines_deleted`.
    pub churn: u64,
    /// Files left out of the size, and why, so the numbers can be checked.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub excluded: Vec<ExcludedFile>,
    /// Binary files counted as changed files with no lines.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub binary: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExcludedFile {
    pub path: String,
    /// `generated` or `excluded_path`.
    pub why: String,
}

/// Whether the contract scan found tracked symbols, found none, or could not
/// run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ContractSurface {
    Clear,
    Touched { symbols: Vec<String> },
    Unknown,
}

/// Every risk signal, each with the evidence that set it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RiskSignals {
    pub sensitive_paths: Vec<String>,
    pub contract_surface: ContractSurface,
    pub gate_policy: Vec<String>,
    pub workflows: Vec<String>,
    pub migrations: Vec<String>,
    pub dependency_manifest: Vec<String>,
    pub from_fork: bool,
    pub first_time_contributor: bool,
    pub authored_by_model: bool,
    /// Inputs that could not be determined, so a reader never mistakes "not
    /// computed" for "clear": `contract_surface` when no diff could be
    /// scanned, `generated_attributes` when the base `.gitattributes` could
    /// not be read. Anything that relaxes review must refuse when this is not
    /// empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unknown: Vec<String>,
}

/// Signal names, as rules and the guardrails spell them.
pub const SIGNAL_NAMES: &[&str] = &[
    "sensitive_paths",
    "contract_surface",
    "gate_policy",
    "workflows",
    "migrations",
    "dependency_manifest",
    "from_fork",
    "first_time_contributor",
    "authored_by_model",
];

/// Size tier. `risky` is reported separately, not as a tier: a one-line change
/// to a workflow is small *and* risky.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SizeTier {
    Trivial,
    Normal,
    Large,
}

/// The measured classification of one change at one head.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeClassification {
    pub size: ChangeSize,
    pub signals: RiskSignals,
    pub tier: SizeTier,
    /// Risk measured from the signals: `none`, `low` or `high`.
    pub computed_risk: String,
    /// What the label shows: the computed risk, raised by a higher `Risk:`
    /// declaration, never lowered by one.
    pub risk: String,
    /// `risk` ranks `high` or above.
    pub risky: bool,
    /// One reason per conclusion, so an operator can see why.
    pub reasons: Vec<String>,
    /// The size thresholds this was measured against.
    pub thresholds: Thresholds,
    /// The `[review.boundaries]` finding; absent when none are configured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boundary: Option<crate::BoundaryFinding>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Thresholds {
    pub trivial: SizeBounds,
    pub pr_size: SizeBounds,
}

/// The `broker push --pr` view of `[review] pr_size` (#239).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrSizeReport {
    pub max_files: u64,
    pub max_changed_lines: u64,
    pub files: u64,
    pub changed_lines: u64,
    pub over_threshold: bool,
    /// Effective reporting/enforcement mode: `warning`, `error` or `off`.
    pub level: PrSizeLevel,
    /// Whether the repository wrote `[review] pr_size` or the default applied.
    pub configured: bool,
    /// `files` and `changed_lines` apply review-policy exclusions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub excluded: Vec<ExcludedFile>,
    /// Unfiltered Git diff totals, when the complete local diff is available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff_totals: Option<PrDiffTotals>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrDiffTotals {
    pub files: u64,
    pub changed_lines: u64,
}

struct ChildReaper {
    child: std::process::Child,
    reaped: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    const LARGE_IO_CHILD: &str = "AETHYME_CHECK_ATTR_LARGE_IO_CHILD";

    fn file(path: &str, added: u64, deleted: u64) -> ChangedFile {
        ChangedFile {
            path: path.into(),
            old_path: None,
            added: Some(added),
            deleted: Some(deleted),
        }
    }

    fn inputs(files: Vec<ChangedFile>) -> ChangeInputs {
        ChangeInputs {
            files,
            contract_symbols: Some(Vec::new()),
            generated: Some(BTreeSet::new()),
            from_fork: Some(false),
            first_time_contributor: Some(false),
            files_complete: true,
            ..Default::default()
        }
    }

    #[test]
    fn a_small_change_is_trivial_with_no_risk() {
        let c = classify(
            &ChangeClassificationPolicy::default(),
            &inputs(vec![file("docs/a.md", 3, 1)]),
        );
        assert_eq!(c.tier, SizeTier::Trivial);
        assert_eq!(c.risk, "none");
        assert!(!c.risky);
        assert_eq!(c.size.churn, 4);
    }

    fn policy_from(pr_size: &str) -> Result<ChangeClassificationPolicy, ChangeClassificationError> {
        ChangeClassificationPolicy::from_toml_str(
            &format!("[review]\npr_size = {pr_size}\n"),
            ".aethyme/config.toml",
        )
    }

    #[test]
    fn pr_size_defaults_are_14_files_and_999_lines_at_warning_level() {
        assert_eq!(DEFAULT_PR_SIZE.max_files, 14);
        assert_eq!(DEFAULT_PR_SIZE.max_changed_lines, 999);
        let policy = ChangeClassificationPolicy::default();
        assert_eq!(policy.pr_size, DEFAULT_PR_SIZE);
        assert_eq!(policy.pr_size_level, PrSizeLevel::Warning);
        let parsed = ChangeClassificationPolicy::from_toml_str("", ".aethyme/config.toml").unwrap();
        assert_eq!(parsed.pr_size, DEFAULT_PR_SIZE);
        assert_eq!(parsed.pr_size_level, PrSizeLevel::Warning);
        assert!(!parsed.pr_size_configured);
    }

    #[test]
    fn pr_size_level_defaults_to_warning_and_parses_error_and_off() {
        let omitted = policy_from("{ max_files = 5, max_changed_lines = 50 }").unwrap();
        assert_eq!(omitted.pr_size_level, PrSizeLevel::Warning);
        assert!(omitted.pr_size_configured);
        for (text, level) in [
            ("warning", PrSizeLevel::Warning),
            ("error", PrSizeLevel::Error),
            ("off", PrSizeLevel::Off),
        ] {
            let policy = policy_from(&format!(
                "{{ max_files = 5, max_changed_lines = 50, level = \"{text}\" }}"
            ))
            .unwrap();
            assert_eq!(policy.pr_size_level, level, "{text}");
            assert_eq!(policy.pr_size.max_files, 5);
            assert_eq!(policy.pr_size.max_changed_lines, 50);
        }
    }

    #[test]
    fn an_unknown_pr_size_level_or_key_is_a_parse_error() {
        for bad in [
            "{ max_files = 5, max_changed_lines = 50, level = \"fatal\" }",
            "{ max_files = 5, max_changed_lines = 50, level = \"Error\" }",
            "{ max_files = 5, max_changed_lines = 50, level = true }",
            "{ max_files = 5, max_changed_lines = 50, severity = \"error\" }",
        ] {
            assert!(
                matches!(
                    policy_from(bad),
                    Err(ChangeClassificationError::Parse { .. })
                ),
                "{bad}"
            );
        }
    }

    #[test]
    fn the_size_report_carries_level_and_over_threshold_in_every_mode() {
        for (text, level) in [
            ("warning", PrSizeLevel::Warning),
            ("error", PrSizeLevel::Error),
            ("off", PrSizeLevel::Off),
        ] {
            let policy = policy_from(&format!(
                "{{ max_files = 5, max_changed_lines = 50, level = \"{text}\" }}"
            ))
            .unwrap();
            let over = classify(&policy, &inputs(vec![file("src/a.rs", 51, 0)]));
            let report = pr_size_report(&policy, &over);
            assert_eq!(report.level, level, "{text}");
            assert!(report.over_threshold, "{text}: over stays flagged");
            assert_eq!(over.tier, SizeTier::Large, "{text}");
            let within = classify(&policy, &inputs(vec![file("src/a.rs", 50, 0)]));
            assert!(!pr_size_report(&policy, &within).over_threshold, "{text}");
        }
    }

    #[test]
    fn exceeding_pr_size_is_large_and_low_risk() {
        let c = classify(
            &ChangeClassificationPolicy::default(),
            &inputs(vec![file("src/a.rs", 1000, 0)]),
        );
        assert_eq!(c.tier, SizeTier::Large);
        assert_eq!(c.computed_risk, "low");
    }

    #[test]
    fn lockfiles_and_generated_files_do_not_count_toward_size() {
        let mut i = inputs(vec![
            file("Cargo.lock", 5000, 4000),
            file("gen/out.rs", 3000, 0),
            file("src/a.rs", 2, 0),
        ]);
        i.generated = Some(["gen/out.rs".to_string()].into());
        let c = classify(&ChangeClassificationPolicy::default(), &i);
        assert_eq!(c.size.files_changed, 1);
        assert_eq!(c.size.churn, 2);
        assert_eq!(c.tier, SizeTier::Trivial);
        // The lockfile still raises the dependency signal.
        assert_eq!(c.signals.dependency_manifest, vec!["Cargo.lock"]);
        assert_eq!(c.computed_risk, "low");
    }

    #[test]
    fn workflows_gate_policy_and_sensitive_paths_are_high_risk() {
        let policy = ChangeClassificationPolicy {
            sensitive_paths: vec!["src/auth/**".into()],
            ..Default::default()
        };
        for path in [
            ".github/workflows/ci.yml",
            ".aethyme/gates.toml",
            ".aethyme/environments.toml",
            "src/auth/token.rs",
            "db/migrations/001.sql",
        ] {
            let c = classify(&policy, &inputs(vec![file(path, 1, 0)]));
            assert_eq!(c.computed_risk, "high", "{path}");
            assert!(c.risky, "{path}");
            assert_eq!(
                c.tier,
                SizeTier::Trivial,
                "{path}: size and risk are separate"
            );
        }
    }

    #[test]
    fn gate_policy_covers_every_config_format_twin() {
        for path in [
            ".aethyme/gates.toml",
            ".aethyme/gates.yaml",
            ".aethyme/gates.yml",
            ".aethyme/config.toml",
            ".aethyme/config.yaml",
            ".aethyme/config.yml",
        ] {
            let c = classify(
                &ChangeClassificationPolicy::default(),
                &inputs(vec![file(path, 1, 0)]),
            );
            assert_eq!(c.signals.gate_policy, vec![path.to_string()], "{path}");
            assert_eq!(c.computed_risk, "high", "{path}");
        }
        // Every stem whose policy routes reviews or gates is covered.
        for stem in ["gates", "config"] {
            for relpath in crate::config_source::candidate_relpaths(stem) {
                assert!(GATE_POLICY.contains(&relpath.as_str()), "{relpath}");
            }
        }
    }

    #[test]
    fn a_touched_contract_symbol_is_high_and_an_unknown_scan_is_not_clear() {
        let mut touched = inputs(vec![file("src/a.rs", 1, 1)]);
        touched.contract_symbols = Some(vec!["check-contract".into()]);
        let c = classify(&ChangeClassificationPolicy::default(), &touched);
        assert_eq!(c.computed_risk, "high");

        let mut unknown = inputs(vec![file("src/a.rs", 1, 1)]);
        unknown.contract_symbols = None;
        let c = classify(&ChangeClassificationPolicy::default(), &unknown);
        assert_eq!(c.signals.contract_surface, ContractSurface::Unknown);
        assert_eq!(
            c.computed_risk, "none",
            "an unknown scan does not raise the label"
        );
        assert_eq!(c.signals.is_set("contract_surface"), Some(true));
    }

    #[test]
    fn a_declaration_raises_risk_but_never_lowers_it() {
        let mut raised = inputs(vec![file("docs/a.md", 1, 0)]);
        raised.declared_risk = Some("High".into());
        let c = classify(&ChangeClassificationPolicy::default(), &raised);
        assert_eq!(
            (c.computed_risk.as_str(), c.risk.as_str()),
            ("none", "high")
        );
        assert!(c.risky);

        let mut lowered = inputs(vec![file(".github/workflows/ci.yml", 1, 0)]);
        lowered.declared_risk = Some("none".into());
        let c = classify(&ChangeClassificationPolicy::default(), &lowered);
        assert_eq!(c.risk, "high");
    }

    #[test]
    fn classification_is_deterministic_whatever_the_input_order() {
        let a = inputs(vec![file("b.rs", 1, 0), file("a.rs", 2, 0)]);
        let b = inputs(vec![file("a.rs", 2, 0), file("b.rs", 1, 0)]);
        let policy = ChangeClassificationPolicy::default();
        assert_eq!(classify(&policy, &a), classify(&policy, &b));
    }

    #[test]
    fn pr_size_distinguishes_review_counts_from_unfiltered_diff_totals() {
        let policy = ChangeClassificationPolicy::default();
        let mut i = inputs(vec![file("src/main.rs", 3, 2), file("generated.rs", 11, 3)]);
        i.generated = Some(BTreeSet::from(["generated.rs".to_string()]));
        let c = classify(&policy, &i);
        let report = pr_size_report(&policy, &c).with_diff_totals(&i.files);
        assert_eq!(report.files, 1);
        assert_eq!(report.changed_lines, 5);
        let raw = report.diff_totals.as_ref().unwrap();
        assert_eq!(raw.files, 2);
        assert_eq!(raw.changed_lines, 19);
        assert_eq!(
            report.excluded,
            vec![ExcludedFile {
                path: "generated.rs".into(),
                why: "generated".into()
            }]
        );
        let value = serde_json::to_value(&report).unwrap();
        assert_eq!(value["diff_totals"]["changed_lines"], 19);
        assert_eq!(value["changed_lines"], 5);
        assert_eq!(
            report.over_threshold,
            pr_size_report(&policy, &c).over_threshold
        );
    }

    #[test]
    fn pr_size_comes_from_the_review_table_and_bounds_are_validated() {
        let policy = ChangeClassificationPolicy::from_toml_str(
            "[review]\npr_size = { max_files = 5, max_changed_lines = 50 }\n",
            "config.toml",
        )
        .unwrap();
        assert!(policy.pr_size_configured);
        assert_eq!(policy.pr_size.max_files, 5);
        // The default trivial bound (40 lines) fits under 50.
        let c = classify(&policy, &inputs(vec![file("a.rs", 60, 0)]));
        assert_eq!(c.tier, SizeTier::Large);
        assert!(pr_size_report(&policy, &c).over_threshold);

        let error = ChangeClassificationPolicy::from_toml_str(
            "[review]\npr_size = { max_files = 2, max_changed_lines = 10 }\n",
            "config.toml",
        )
        .unwrap_err();
        assert!(error.to_string().contains("trivial"), "{error}");
    }

    #[test]
    fn a_rename_out_of_a_watched_path_still_sets_its_signal() {
        let renamed = ChangedFile {
            old_path: Some(".github/workflows/ci.yml".into()),
            ..file("docs/ci.yml", 0, 0)
        };
        let c = classify(
            &ChangeClassificationPolicy::default(),
            &inputs(vec![renamed]),
        );
        assert_eq!(c.signals.workflows, vec![".github/workflows/ci.yml"]);
        assert!(c.risky);
    }

    #[test]
    fn unknown_provenance_and_a_truncated_file_list_are_not_clear() {
        let mut i = inputs(vec![file("docs/a.md", 1, 0)]);
        i.from_fork = None;
        i.first_time_contributor = None;
        i.files_complete = false;
        let c = classify(&ChangeClassificationPolicy::default(), &i);
        for name in [
            "from_fork",
            "first_time_contributor",
            "workflows",
            "sensitive_paths",
        ] {
            assert_eq!(c.signals.is_set(name), Some(true), "{name}");
        }
    }

    #[test]
    fn numstat_z_reads_renames_and_binary_files() {
        let out = "3\t1\tsrc/a.rs\0-\t-\timg.png\x002\t0\t\0old.rs\0new.rs\0";
        let files = parse_numstat_z(out);
        assert_eq!(
            files,
            vec![
                file("src/a.rs", 3, 1),
                ChangedFile {
                    path: "img.png".into(),
                    old_path: None,
                    added: None,
                    deleted: None
                },
                ChangedFile {
                    old_path: Some("old.rs".into()),
                    ..file("new.rs", 2, 0)
                },
            ]
        );
    }

    #[test]
    fn linguist_generated_paths_handles_large_input_and_output_with_a_watchdog() {
        if std::env::var_os(LARGE_IO_CHILD).is_some() {
            assert_large_check_attr_round_trip();
            return;
        }

        // Run the real probe in an owned child so a regression to sequential
        // pipe writes cannot wedge the whole test process. The bounded runner
        // kills and reaps only this child; closing its input also lets Git
        // observe EOF if the child expires during the probe.
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "change_classification::tests::linguist_generated_paths_handles_large_input_and_output_with_a_watchdog",
            ])
            .env(LARGE_IO_CHILD, "1");
        let result = crate::bounded_output::output_limited(
            &mut command,
            std::time::Duration::from_secs(15),
            64 * 1024,
        )
        .expect("run bounded large check-attr test child");
        match result {
            crate::bounded_output::LimitedOutput::Completed(output) => assert!(
                output.status.success(),
                "large check-attr test child failed: {}",
                String::from_utf8_lossy(&output.stderr)
            ),
            crate::bounded_output::LimitedOutput::Deadline => {
                panic!("large check-attr test child exceeded its 15-second watchdog")
            }
            crate::bounded_output::LimitedOutput::OutputLimit => {
                panic!("large check-attr test child exceeded its output cap")
            }
        }
    }

    fn assert_large_check_attr_round_trip() {
        let repository = tempfile::tempdir().unwrap();
        let root = repository.path();
        let run_git = |args: &[&str]| {
            let output = crate::git::git_command()
                .current_dir(root)
                .env("GIT_AUTHOR_NAME", "Aethyme test")
                .env("GIT_AUTHOR_EMAIL", "aethyme-test@example.invalid")
                .env("GIT_COMMITTER_NAME", "Aethyme test")
                .env("GIT_COMMITTER_EMAIL", "aethyme-test@example.invalid")
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "git {args:?} failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            output
        };
        run_git(&["init", "-q"]);
        std::fs::write(root.join(".gitattributes"), "*.rs linguist-generated\n").unwrap();
        run_git(&["add", ".gitattributes"]);
        run_git(&["commit", "-qm", "fixture"]);
        let base = String::from_utf8(run_git(&["rev-parse", "HEAD"]).stdout)
            .unwrap()
            .trim()
            .to_owned();

        // Both directions exceed common pipe capacities: stdin carries over
        // 100 KiB of paths, and check-attr returns several hundred KiB.
        let paths: Vec<String> = (0..4096)
            .map(|index| format!("generated/file-{index:05}.rs"))
            .collect();
        let generated = linguist_generated_paths(root, &base, &paths)
            .expect("base attributes should be readable");
        assert_eq!(generated.len(), paths.len());
        assert!(paths.iter().all(|path| generated.contains(path)));
    }

    fn boundary_policy(extra: &str) -> ChangeClassificationPolicy {
        ChangeClassificationPolicy::from_toml_str(
            &format!(
                "[review.boundaries]\nlevel = \"error\"\n\
                 groups = {{ backend = [\"backend/**\"], frontend = [\"frontend/**\"] }}\n\
                 shared = [\"contracts/**\"]\n{extra}"
            ),
            ".aethyme/config.toml",
        )
        .unwrap()
    }

    #[test]
    fn boundaries_are_absent_without_the_table_and_measured_with_it() {
        let change = classify(
            &ChangeClassificationPolicy::default(),
            &inputs(vec![
                file("backend/a.rs", 1, 0),
                file("frontend/b.ts", 1, 0),
            ]),
        );
        assert!(change.boundary.is_none());
        let change = classify(
            &boundary_policy(""),
            &inputs(vec![
                file("backend/a.rs", 1, 0),
                file("frontend/b.ts", 1, 0),
            ]),
        );
        let boundary = change.boundary.expect("boundaries configured");
        assert_eq!(boundary.status, crate::BoundaryStatus::Crossed);
        assert_eq!(boundary.groups_touched, ["backend", "frontend"]);
    }

    #[test]
    fn a_rename_counts_both_its_source_and_its_destination() {
        let mut renamed = file("frontend/moved.ts", 0, 0);
        renamed.old_path = Some("backend/moved.ts".into());
        let change = classify(&boundary_policy(""), &inputs(vec![renamed]));
        let boundary = change.boundary.unwrap();
        assert_eq!(boundary.status, crate::BoundaryStatus::Crossed);
        assert_eq!(boundary.groups_touched, ["backend", "frontend"]);
    }

    #[test]
    fn lockfiles_generated_files_and_excluded_paths_never_count_toward_a_group() {
        let policy = boundary_policy("");
        let mut generated_inputs = inputs(vec![
            file("backend/a.rs", 1, 0),
            file("frontend/package-lock.json", 5, 5),
            file("frontend/gen/client.ts", 5, 5),
        ]);
        generated_inputs.generated = Some(["frontend/gen/client.ts".to_string()].into());
        let boundary = classify(&policy, &generated_inputs).boundary.unwrap();
        assert_eq!(boundary.groups_touched, ["backend"]);
        assert_eq!(boundary.status, crate::BoundaryStatus::Allowed);

        let mut excluded = boundary_policy("");
        excluded.exclude_paths = vec!["frontend/snapshots/**".into()];
        let boundary = classify(
            &excluded,
            &inputs(vec![
                file("backend/a.rs", 1, 0),
                file("frontend/snapshots/x.snap", 1, 0),
            ]),
        )
        .boundary
        .unwrap();
        assert_eq!(boundary.groups_touched, ["backend"]);
    }

    #[test]
    fn a_rename_out_of_a_generated_path_does_not_hide_a_crossing_source() {
        // The source of a rename is counted unless it is itself excluded.
        let mut renamed = file("backend/a.rs", 0, 0);
        renamed.old_path = Some("frontend/a.rs".into());
        let boundary = classify(&boundary_policy(""), &inputs(vec![renamed]))
            .boundary
            .unwrap();
        assert_eq!(boundary.status, crate::BoundaryStatus::Crossed);
    }

    #[test]
    fn an_incomplete_provider_file_list_is_unknown() {
        let mut partial = inputs(vec![file("backend/a.rs", 1, 0)]);
        partial.files_complete = false;
        let boundary = classify(&boundary_policy(""), &partial).boundary.unwrap();
        assert_eq!(boundary.status, crate::BoundaryStatus::Unknown);
    }

    #[test]
    fn exemption_evidence_reaches_the_finding_through_the_inputs() {
        let mut exempt = inputs(vec![
            file("backend/a.rs", 1, 0),
            file("frontend/b.ts", 1, 0),
        ]);
        exempt.boundary_evidence = crate::BoundaryEvidence {
            labels: vec!["aethyme/boundary-exempt".into()],
            trailer_reason: None,
        };
        let policy = boundary_policy("exempt_labels = [\"aethyme/boundary-exempt\"]\n");
        let boundary = classify(&policy, &exempt).boundary.unwrap();
        assert_eq!(boundary.exemptions.len(), 1);
        assert!(!boundary.refuses_in_error_mode());
    }

    #[test]
    fn an_invalid_boundaries_table_is_a_load_error_naming_the_file() {
        let error = ChangeClassificationPolicy::from_toml_str(
            "[review.boundaries]\ngroups = { a = [\"a/*.ts\"] }\n",
            ".aethyme/config.toml",
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains(".aethyme/config.toml"), "{error}");
        assert!(error.contains("[review.boundaries]"), "{error}");
        assert!(error.contains("a/*.ts"), "{error}");
    }

    #[cfg(unix)]
    #[test]
    fn check_attr_input_writer_errors_are_propagated_after_child_exit() {
        let mut command = std::process::Command::new("sh");
        command.args(["-c", "exit 0"]);
        let error = run_child_with_input(command, vec![b'x'; 1024 * 1024], 1024)
            .expect_err("a child that exits without reading must fail the input write");
        assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe, "{error}");
    }
}
