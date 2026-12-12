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

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::review_trigger::{path_matches, risk_rank};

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

fn default_schema_version() -> u32 {
    CHANGE_CLASSIFICATION_SCHEMA_VERSION
}
fn default_true() -> bool {
    true
}
fn default_migrations() -> Vec<String> {
    DEFAULT_MIGRATIONS.iter().map(|s| s.to_string()).collect()
}
fn default_trivial() -> SizeBounds {
    DEFAULT_TRIVIAL
}
fn default_contract_doc() -> String {
    crate::contract_check::DEFAULT_CONSUMERS_DOC.to_string()
}
fn default_pr_size() -> SizeBounds {
    DEFAULT_PR_SIZE
}
fn default_pr_size_level() -> PrSizeLevel {
    PrSizeLevel::Warning
}

impl Default for ChangeClassificationPolicy {
    fn default() -> Self {
        Self {
            schema_version: CHANGE_CLASSIFICATION_SCHEMA_VERSION,
            sensitive_paths: Vec::new(),
            migration_paths: default_migrations(),
            exclude_paths: Vec::new(),
            exclude_lockfiles: true,
            trivial: DEFAULT_TRIVIAL,
            contract_doc: default_contract_doc(),
            contract_doc_configured: false,
            pr_size: DEFAULT_PR_SIZE,
            pr_size_configured: false,
            pr_size_level: PrSizeLevel::Warning,
            boundaries: None,
        }
    }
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

impl ChangeClassificationPolicy {
    /// Load from `.aethyme/config.toml`; an absent file or table is the
    /// documented default. A newer schema refuses rather than defaulting.
    pub fn load(root: &Path) -> Result<Self, ChangeClassificationError> {
        // `.aethyme/config.toml`, `.yaml` or `.yml` (#1223), as TOML text.
        let Some((path, text)) =
            aethyme_config::read_config_toml(&root.join(aethyme_config::CONFIG_DIR), "config")?
        else {
            return Ok(Self::default());
        };
        let display = path.display().to_string();
        Self::from_toml_str(&text, &display)
    }

    /// Parse the policy out of a whole `.aethyme/config.toml`.
    pub fn from_toml_str(text: &str, display: &str) -> Result<Self, ChangeClassificationError> {
        let value: toml::Value =
            text.parse()
                .map_err(|source| ChangeClassificationError::Parse {
                    path: display.to_string(),
                    source,
                })?;
        let review = value.get("review");
        let mut policy: Self = match review.and_then(|review| review.get("classification")) {
            Some(table) => {
                table
                    .clone()
                    .try_into()
                    .map_err(|source| ChangeClassificationError::Parse {
                        path: display.to_string(),
                        source,
                    })?
            }
            None => Self::default(),
        };
        policy.contract_doc_configured = review
            .and_then(|review| review.get("classification"))
            .and_then(|table| table.get("contract_doc"))
            .is_some();
        if let Some(pr_size) = review.and_then(|review| review.get("pr_size")) {
            let pr_size: PrSizeConfig =
                pr_size
                    .clone()
                    .try_into()
                    .map_err(|source| ChangeClassificationError::Parse {
                        path: display.to_string(),
                        source,
                    })?;
            policy.pr_size = SizeBounds {
                max_files: pr_size.max_files,
                max_changed_lines: pr_size.max_changed_lines,
            };
            policy.pr_size_level = pr_size.level;
            policy.pr_size_configured = true;
        }
        if let Some(table) = review.and_then(|review| review.get("boundaries")) {
            policy.boundaries =
                Some(crate::BoundaryPolicy::from_value(table).map_err(|message| {
                    ChangeClassificationError::Boundaries {
                        path: display.to_string(),
                        message,
                    }
                })?);
        }
        policy.validate(display)?;
        Ok(policy)
    }

    fn validate(&self, path: &str) -> Result<(), ChangeClassificationError> {
        if self.schema_version > CHANGE_CLASSIFICATION_SCHEMA_VERSION {
            return Err(ChangeClassificationError::UnsupportedSchema {
                path: path.to_string(),
                found: self.schema_version,
                supported: CHANGE_CLASSIFICATION_SCHEMA_VERSION,
            });
        }
        let positive = |bounds: SizeBounds| bounds.max_files > 0 && bounds.max_changed_lines > 0;
        if !positive(self.pr_size) {
            return Err(ChangeClassificationError::InvalidBounds {
                path: path.to_string(),
                key: "[review] pr_size",
            });
        }
        if !positive(self.trivial)
            || self.trivial.max_files > self.pr_size.max_files
            || self.trivial.max_changed_lines > self.pr_size.max_changed_lines
        {
            return Err(ChangeClassificationError::InvalidBounds {
                path: path.to_string(),
                key: "[review.classification] trivial",
            });
        }
        Ok(())
    }

    fn excluded_from_size(&self, path: &str) -> bool {
        let lockfile = self.exclude_lockfiles
            && DEFAULT_SIZE_EXCLUDES
                .iter()
                .any(|pattern| path_matches(pattern, path));
        lockfile
            || self
                .exclude_paths
                .iter()
                .any(|pattern| path_matches(pattern, path))
    }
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
    pub from_fork: bool,
    pub first_time_contributor: bool,
    pub authored_by_model: bool,
    /// Whether `from_fork` and `first_time_contributor` were read from the
    /// provider. `false` (the default) reports both as unknown: a failed
    /// lookup must never read as "not a fork".
    pub provenance_known: bool,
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

impl ContractSurface {
    /// Whether this can be relied on as "no contract touched".
    pub fn is_clear(&self) -> bool {
        matches!(self, Self::Clear)
    }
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

impl RiskSignals {
    /// Whether the named signal is set. An unknown contract scan counts as set:
    /// a caller relaxing something on "no contract touched" must not do so on
    /// a scan that never ran.
    pub fn is_set(&self, name: &str) -> Option<bool> {
        if !SIGNAL_NAMES.contains(&name) {
            return None;
        }
        // Not determined is not clear.
        if self.unknown.iter().any(|unknown| unknown == name) {
            return Some(true);
        }
        Some(match name {
            "sensitive_paths" => !self.sensitive_paths.is_empty(),
            "contract_surface" => !self.contract_surface.is_clear(),
            "gate_policy" => !self.gate_policy.is_empty(),
            "workflows" => !self.workflows.is_empty(),
            "migrations" => !self.migrations.is_empty(),
            "dependency_manifest" => !self.dependency_manifest.is_empty(),
            "from_fork" => self.from_fork,
            "first_time_contributor" => self.first_time_contributor,
            "authored_by_model" => self.authored_by_model,
            _ => return None,
        })
    }

    /// The names of every set signal, in [`SIGNAL_NAMES`] order.
    pub fn set_names(&self) -> Vec<&'static str> {
        SIGNAL_NAMES
            .iter()
            .copied()
            .filter(|name| self.is_set(name) == Some(true))
            .collect()
    }
}

/// Size tier. `risky` is reported separately, not as a tier: a one-line change
/// to a workflow is small *and* risky.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SizeTier {
    Trivial,
    Normal,
    Large,
}

impl SizeTier {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Trivial => "trivial",
            Self::Normal => "normal",
            Self::Large => "large",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "trivial" => Some(Self::Trivial),
            "normal" => Some(Self::Normal),
            "large" => Some(Self::Large),
            _ => None,
        }
    }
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

fn matching(patterns: &[impl AsRef<str>], paths: &[&str]) -> Vec<String> {
    paths
        .iter()
        .filter(|path| {
            patterns
                .iter()
                .any(|pattern| path_matches(pattern.as_ref(), path))
        })
        .map(|path| path.to_string())
        .collect()
}

/// Measure one change.
pub fn classify(
    policy: &ChangeClassificationPolicy,
    inputs: &ChangeInputs,
) -> ChangeClassification {
    let mut files: Vec<&ChangedFile> = inputs.files.iter().collect();
    files.sort_by(|a, b| a.path.cmp(&b.path));
    files.dedup_by(|a, b| a.path == b.path);
    let paths: Vec<&str> = files.iter().map(|file| file.path.as_str()).collect();
    // Path signals look at every path the change touches: renamed-from paths
    // and any the caller read from the diff, not only the new names.
    let mut signal_path_set: BTreeSet<&str> = paths.iter().copied().collect();
    signal_path_set.extend(files.iter().filter_map(|file| file.old_path.as_deref()));
    signal_path_set.extend(inputs.extra_signal_paths.iter().map(String::as_str));
    let signal_paths: Vec<&str> = signal_path_set.into_iter().collect();

    let mut size = ChangeSize::default();
    for file in &files {
        if inputs
            .generated
            .as_ref()
            .is_some_and(|generated| generated.contains(&file.path))
        {
            size.excluded.push(ExcludedFile {
                path: file.path.clone(),
                why: "generated".into(),
            });
            continue;
        }
        if policy.excluded_from_size(&file.path) {
            size.excluded.push(ExcludedFile {
                path: file.path.clone(),
                why: "excluded_path".into(),
            });
            continue;
        }
        size.files_changed += 1;
        match (file.added, file.deleted) {
            (Some(added), Some(deleted)) => {
                size.lines_added += added;
                size.lines_deleted += deleted;
            }
            _ => size.binary.push(file.path.clone()),
        }
    }
    size.churn = size.lines_added + size.lines_deleted;

    let contract_surface = match &inputs.contract_symbols {
        None => ContractSurface::Unknown,
        Some(symbols) if symbols.is_empty() => ContractSurface::Clear,
        Some(symbols) => {
            let mut symbols = symbols.clone();
            symbols.sort();
            symbols.dedup();
            ContractSurface::Touched { symbols }
        }
    };
    let signals = RiskSignals {
        sensitive_paths: matching(&policy.sensitive_paths, &signal_paths),
        contract_surface,
        gate_policy: matching(GATE_POLICY, &signal_paths),
        workflows: matching(WORKFLOWS, &signal_paths),
        migrations: matching(&policy.migration_paths, &signal_paths),
        dependency_manifest: matching(DEPENDENCY_MANIFESTS, &signal_paths),
        from_fork: inputs.from_fork,
        first_time_contributor: inputs.first_time_contributor,
        authored_by_model: inputs.authored_by_model,
        unknown: {
            let mut unknown = Vec::new();
            if inputs.contract_symbols.is_none() {
                unknown.push("contract_surface".to_string());
            }
            if inputs.generated.is_none() {
                unknown.push("generated_attributes".to_string());
            }
            if !inputs.provenance_known {
                unknown.push("from_fork".to_string());
                unknown.push("first_time_contributor".to_string());
            }
            if !inputs.files_complete {
                for name in [
                    "sensitive_paths",
                    "gate_policy",
                    "workflows",
                    "migrations",
                    "dependency_manifest",
                ] {
                    unknown.push(name.to_string());
                }
            }
            unknown
        },
    };

    let mut reasons = Vec::new();
    let within = |bounds: SizeBounds| {
        size.files_changed <= bounds.max_files && size.churn <= bounds.max_changed_lines
    };
    let tier = if !within(policy.pr_size) {
        reasons.push(format!(
            "large: {} files and {} changed lines exceed [review] pr_size ({} files, {} lines)",
            size.files_changed,
            size.churn,
            policy.pr_size.max_files,
            policy.pr_size.max_changed_lines
        ));
        SizeTier::Large
    } else if within(policy.trivial) {
        reasons.push(format!(
            "trivial: {} files and {} changed lines are within trivial ({} files, {} lines)",
            size.files_changed,
            size.churn,
            policy.trivial.max_files,
            policy.trivial.max_changed_lines
        ));
        SizeTier::Trivial
    } else {
        reasons.push(format!(
            "normal: {} files and {} changed lines",
            size.files_changed, size.churn
        ));
        SizeTier::Normal
    };

    // High: anything that changes what others rely on, or arrives untrusted.
    // Low: dependencies, a first-time author, or sheer size. An unknown
    // contract scan does not raise the label -- that would flag every pull
    // request whenever the diff text is unavailable -- but it never counts as
    // clear for anything that relaxes review.
    let mut high = Vec::new();
    for (name, set) in [
        ("sensitive_paths", !signals.sensitive_paths.is_empty()),
        (
            "contract_surface",
            matches!(signals.contract_surface, ContractSurface::Touched { .. }),
        ),
        ("gate_policy", !signals.gate_policy.is_empty()),
        ("workflows", !signals.workflows.is_empty()),
        ("migrations", !signals.migrations.is_empty()),
        ("from_fork", signals.from_fork),
    ] {
        if set {
            high.push(name);
        }
    }
    let mut low = Vec::new();
    for (name, set) in [
        (
            "dependency_manifest",
            !signals.dependency_manifest.is_empty(),
        ),
        ("first_time_contributor", signals.first_time_contributor),
        ("large", tier == SizeTier::Large),
    ] {
        if set {
            low.push(name);
        }
    }
    let computed_risk = if !high.is_empty() {
        reasons.push(format!("risk high: {}", high.join(", ")));
        "high"
    } else if !low.is_empty() {
        reasons.push(format!("risk low: {}", low.join(", ")));
        "low"
    } else {
        "none"
    }
    .to_string();
    let risk = match &inputs.declared_risk {
        Some(declared) if risk_rank(declared) > risk_rank(&computed_risk) => {
            reasons.push(format!(
                "risk raised to `{}` by a `Risk:` declaration",
                declared.trim().to_ascii_lowercase()
            ));
            declared.trim().to_ascii_lowercase()
        }
        _ => computed_risk.clone(),
    };
    let risky = risk_rank(&risk) >= risk_rank("high");

    // Counted paths: every path the change touches, a rename's source and
    // destination both, minus what the size leaves out (generated files,
    // lockfiles, `exclude_paths`).
    let boundary = policy.boundaries.as_ref().map(|boundaries| {
        let generated = |path: &str| {
            inputs
                .generated
                .as_ref()
                .is_some_and(|generated| generated.contains(path))
        };
        let counted: Vec<String> = signal_paths
            .iter()
            .filter(|path| !generated(path) && !policy.excluded_from_size(path))
            .map(|path| path.to_string())
            .collect();
        crate::boundaries::measure(
            boundaries,
            &counted,
            inputs.files_complete,
            &inputs.boundary_evidence,
        )
    });

    ChangeClassification {
        size,
        signals,
        tier,
        computed_risk,
        risk,
        risky,
        reasons,
        thresholds: Thresholds {
            trivial: policy.trivial,
            pr_size: policy.pr_size,
        },
        boundary,
    }
}

/// One line for the owned comment.
pub fn summary_line(classification: &ChangeClassification) -> String {
    let signals = classification.signals.set_names();
    let mut line = format!(
        "Size **{}** ({} files, +{}/−{}); risk **{}**",
        classification.tier.as_str(),
        classification.size.files_changed,
        classification.size.lines_added,
        classification.size.lines_deleted,
        classification.risk
    );
    if !signals.is_empty() {
        line.push_str(&format!(" — signals: {}", signals.join(", ")));
    }
    if !classification.signals.unknown.is_empty() {
        line.push_str(&format!(
            " (not determined: {})",
            classification.signals.unknown.join(", ")
        ));
    }
    line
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

impl PrSizeReport {
    /// Bind raw totals from the same diff used for classification. Policy
    /// thresholds continue to apply to the existing filtered review counts.
    pub fn with_diff_totals(mut self, files: &[ChangedFile]) -> Self {
        let unique: BTreeMap<&str, &ChangedFile> = files
            .iter()
            .map(|file| (file.path.as_str(), file))
            .collect();
        self.diff_totals = Some(PrDiffTotals {
            files: unique.len() as u64,
            changed_lines: unique
                .values()
                .map(|file| match (file.added, file.deleted) {
                    (Some(added), Some(deleted)) => added + deleted,
                    _ => 0,
                })
                .sum(),
        });
        self
    }
}

/// Compare a change against `[review] pr_size`.
pub fn pr_size_report(
    policy: &ChangeClassificationPolicy,
    classification: &ChangeClassification,
) -> PrSizeReport {
    PrSizeReport {
        max_files: policy.pr_size.max_files,
        max_changed_lines: policy.pr_size.max_changed_lines,
        files: classification.size.files_changed,
        changed_lines: classification.size.churn,
        over_threshold: classification.tier == SizeTier::Large,
        level: policy.pr_size_level,
        configured: policy.pr_size_configured,
        excluded: classification.size.excluded.clone(),
        diff_totals: None,
    }
}

/// Parse `git diff --numstat -z` output.
///
/// With `-z` each record is `added\tdeleted\tpath\0`, and a rename is
/// `added\tdeleted\t\0old\0new\0`; the new path is the one that counts. A
/// binary file reports `-` for both counts.
pub fn parse_numstat_z(output: &str) -> Vec<ChangedFile> {
    let mut files = Vec::new();
    let mut fields = output.split('\0');
    while let Some(record) = fields.next() {
        if record.is_empty() {
            continue;
        }
        let mut parts = record.splitn(3, '\t');
        let (Some(added), Some(deleted), Some(path)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let (path, old_path) = if path.is_empty() {
            // Rename: the old path, then the new one.
            let old = fields.next().map(String::from);
            match fields.next() {
                Some(new) => (new.to_string(), old),
                None => continue,
            }
        } else {
            (path.to_string(), None)
        };
        files.push(ChangedFile {
            path,
            old_path,
            added: added.parse().ok(),
            deleted: deleted.parse().ok(),
        });
    }
    files
}

/// Paths the BASE commit's `.gitattributes` marks `linguist-generated`.
///
/// Read from `base`, never from the change's own head: a pull request that
/// adds or edits `.gitattributes` to mark its own files generated must not be
/// able to shrink its size and tier. The base tree is loaded into a temporary
/// index and queried with `check-attr --cached`, which works on every Git the
/// broker supports (`--source` needs 2.40, above `MINIMUM_GIT_VERSION`).
///
/// `None` means the base attributes could not be read. The caller then counts
/// every file toward the size -- the safe direction -- and reports the input
/// as unknown so nothing relaxes review on it.
pub fn linguist_generated_paths(
    root: &Path,
    base: &str,
    paths: &[String],
) -> Option<BTreeSet<String>> {
    let mut found = BTreeSet::new();
    if paths.is_empty() {
        return Some(found);
    }
    let index_dir = tempfile::tempdir().ok()?;
    let index = index_dir.path().join("base-index");
    let read_tree = crate::git::git_command()
        .current_dir(root)
        .env("GIT_INDEX_FILE", &index)
        .args(["read-tree", base])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .ok()?;
    if !read_tree.success() {
        return None;
    }
    let mut command = crate::git::git_command();
    command
        .current_dir(root)
        .env("GIT_INDEX_FILE", &index)
        .args([
            "check-attr",
            "--cached",
            "-z",
            "--stdin",
            "linguist-generated",
        ]);
    let mut input = Vec::new();
    for path in paths {
        input.extend_from_slice(path.as_bytes());
        input.push(0);
    }
    let max_output_bytes = input.len().checked_add(paths.len().checked_mul(64)?)?;
    let output = run_child_with_input(command, input, max_output_bytes).ok()?;
    if !output.status.success() {
        return None;
    }
    // `-z` output is `path\0attribute\0value\0` per path.
    let text = String::from_utf8_lossy(&output.stdout);
    let fields: Vec<&str> = text.split('\0').collect();
    for record in fields.chunks(3) {
        if let [path, _attribute, value] = record
            && matches!(*value, "set" | "true")
        {
            found.insert((*path).to_string());
        }
    }
    Some(found)
}

/// Own the child while stdin and stdout make progress concurrently. Writing
/// first can deadlock when the child fills stdout before it has read all of
/// stdin. Keep the Child available until `wait` succeeds so every error path
/// can kill and reap it before joining workers.
fn run_child_with_input(
    mut command: std::process::Command,
    input: Vec<u8>,
    max_output_bytes: usize,
) -> std::io::Result<std::process::Output> {
    use std::io::{Read, Write};
    use std::process::Stdio;

    let output_limit = max_output_bytes
        .checked_add(1)
        .ok_or_else(|| std::io::Error::other("check-attr output limit overflow"))?;
    let mut child = ChildReaper::new(
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?,
    );
    let Some(mut stdin) = child.child.stdin.take() else {
        let error = std::io::Error::other("child stdin was not piped");
        return Err(terminate_after_error(&mut child, error));
    };
    let Some(stdout) = child.child.stdout.take() else {
        drop(stdin);
        let error = std::io::Error::other("child stdout was not piped");
        return Err(terminate_after_error(&mut child, error));
    };
    let writer = match std::thread::Builder::new()
        .name("git check-attr stdin".into())
        .spawn(move || stdin.write_all(&input))
    {
        Ok(writer) => writer,
        Err(error) => {
            drop(stdout);
            return Err(terminate_after_error(&mut child, error));
        }
    };
    let reader = match std::thread::Builder::new()
        .name("git check-attr stdout".into())
        .spawn(move || {
            let mut bytes = Vec::new();
            stdout
                .take(output_limit as u64)
                .read_to_end(&mut bytes)
                .map(|_| bytes)
        }) {
        Ok(reader) => reader,
        Err(error) => {
            let cleanup = child.terminate();
            let child_reaped = cleanup.is_ok();
            let error = add_error_context(error, "reap check-attr child", cleanup);
            if child_reaped {
                return Err(add_error_context(
                    error,
                    "finish check-attr input writer",
                    join_writer(writer),
                ));
            }
            crate::warn_unrecorded(
                "join check-attr input writer after child cleanup failed",
                Err::<(), _>(std::io::Error::other(
                    "writer left detached while ChildReaper retries cleanup",
                )),
            );
            drop(writer);
            return Err(error);
        }
    };

    let status = match child.wait() {
        Ok(status) => status,
        Err(error) => {
            let cleanup = child.terminate();
            let child_reaped = cleanup.is_ok();
            let error = add_error_context(error, "reap check-attr child", cleanup);
            if child_reaped {
                let error =
                    add_error_context(error, "finish check-attr input writer", join_writer(writer));
                return Err(add_error_context(
                    error,
                    "finish check-attr output reader",
                    join_reader(reader).map(|_| ()),
                ));
            }
            crate::warn_unrecorded(
                "join check-attr input writer after child cleanup failed",
                Err::<(), _>(std::io::Error::other(
                    "writer left detached while ChildReaper retries cleanup",
                )),
            );
            crate::warn_unrecorded(
                "join check-attr output reader after child cleanup failed",
                Err::<(), _>(std::io::Error::other(
                    "reader left detached while ChildReaper retries cleanup",
                )),
            );
            drop(writer);
            drop(reader);
            return Err(error);
        }
    };
    let written = join_writer(writer);
    let stdout = join_reader(reader);
    let stdout = match (written, stdout) {
        (Ok(()), Ok(stdout)) => stdout,
        (Err(write_error), Ok(_)) => return Err(write_error),
        (Ok(()), Err(read_error)) => return Err(read_error),
        (Err(write_error), Err(read_error)) => {
            return Err(std::io::Error::other(format!(
                "check-attr stdin failed: {write_error}; stdout failed: {read_error}"
            )));
        }
    };
    if stdout.len() > max_output_bytes {
        return Err(std::io::Error::other(
            "git check-attr output exceeded the expected bound",
        ));
    }
    Ok(std::process::Output {
        status,
        stdout,
        stderr: Vec::new(),
    })
}

struct ChildReaper {
    child: std::process::Child,
    reaped: bool,
}

impl ChildReaper {
    fn new(child: std::process::Child) -> Self {
        Self {
            child,
            reaped: false,
        }
    }

    fn wait(&mut self) -> std::io::Result<std::process::ExitStatus> {
        let status = self.child.wait()?;
        self.reaped = true;
        Ok(status)
    }

    fn terminate(&mut self) -> std::io::Result<()> {
        match self.child.try_wait() {
            Ok(Some(_)) => {
                self.reaped = true;
                Ok(())
            }
            Ok(None) => self.kill_and_reap(),
            Err(inspect_error) => match self.kill_and_reap() {
                Ok(()) => Ok(()),
                Err(cleanup_error) => Err(std::io::Error::other(format!(
                    "could not inspect check-attr child: {inspect_error}; cleanup failed: {cleanup_error}"
                ))),
            },
        }
    }

    fn kill_and_reap(&mut self) -> std::io::Result<()> {
        match self.child.kill() {
            Ok(()) => {
                self.child.wait()?;
                self.reaped = true;
                Ok(())
            }
            Err(kill_error) => match self.child.try_wait() {
                Ok(Some(_)) => {
                    // The child exited between the first poll and kill(); the
                    // successful status poll has reaped it already.
                    self.reaped = true;
                    Ok(())
                }
                Ok(None) => Err(kill_error),
                Err(inspect_error) => Err(std::io::Error::other(format!(
                    "could not stop check-attr child: {kill_error}; could not confirm its exit: {inspect_error}"
                ))),
            },
        }
    }
}

impl Drop for ChildReaper {
    fn drop(&mut self) {
        if !self.reaped {
            crate::warn_unrecorded("stop and reap check-attr child", self.terminate());
        }
    }
}

fn terminate_after_error(child: &mut ChildReaper, error: std::io::Error) -> std::io::Error {
    add_error_context(error, "reap check-attr child", child.terminate())
}

fn join_writer(writer: std::thread::JoinHandle<std::io::Result<()>>) -> std::io::Result<()> {
    writer
        .join()
        .map_err(|_| std::io::Error::other("child stdin writer panicked"))?
}

fn join_reader(
    reader: std::thread::JoinHandle<std::io::Result<Vec<u8>>>,
) -> std::io::Result<Vec<u8>> {
    reader
        .join()
        .map_err(|_| std::io::Error::other("child stdout reader panicked"))?
}

fn add_error_context(
    error: std::io::Error,
    action: &str,
    cleanup: std::io::Result<()>,
) -> std::io::Error {
    match cleanup {
        Ok(()) => error,
        Err(cleanup) => std::io::Error::other(format!("{error}; could not {action}: {cleanup}")),
    }
}

impl From<aethyme_config::ConfigSourceError> for ChangeClassificationError {
    fn from(error: aethyme_config::ConfigSourceError) -> Self {
        Self::Config(Box::new(error))
    }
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
            provenance_known: true,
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
        i.provenance_known = false;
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
