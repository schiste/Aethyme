//! `[review.boundaries]`: named path groups a pull request must not mix.
//!
//! A repository names groups of paths (`backend`, `frontend`), says which
//! groups may travel together, and the broker measures every change against
//! that. The decision is a pure function of the configured globs and the
//! change's paths: same policy and same paths, same answer, no history and no
//! provider read.
//!
//! Semantics, pinned by the tests below and by the review-routing guide:
//!
//! * A path counts toward **every** group whose globs match it. Groups may
//!   overlap. A path in no group is neutral.
//! * A path matching `shared` never counts toward any group, even one whose
//!   globs also match it.
//! * A rename counts both its source and its destination. Lockfiles, files the
//!   base commit's `.gitattributes` marks `linguist-generated` and
//!   `[review.classification] exclude_paths` are left out, exactly as they are
//!   left out of the change size.
//! * The groups a change touches are *allowed* together when at most one group
//!   is touched, or when they are a subset of one `allow` set. Otherwise the
//!   change *crossed* a boundary. A change whose file list is incomplete is
//!   *unknown*: no path-based conclusion can be drawn from a partial list.
//! * Globs are `**` (any number of segments, including none), `*` (exactly one
//!   whole segment) and literal segments. Anything else is rejected at load,
//!   because the matcher would silently never match it.
//! * An exemption never changes the finding. It records why enforcement did
//!   not apply, and is shown wherever the finding is.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

/// The commit trailer that exempts a change, lowercased as trailers are read.
pub const BOUNDARY_EXEMPT_TRAILER: &str = "boundary-exempt";

/// How many example paths each touched group keeps in a finding.
pub const BOUNDARY_EXAMPLES_PER_GROUP: usize = 3;

/// The suffix, under `label_prefix`, of the label a crossed change carries.
pub const BOUNDARY_LABEL_KIND: &str = "boundary";

/// How Aethyme reports a pull request that crosses a boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum BoundaryLevel {
    /// Report the crossing after `broker push --pr` succeeds.
    #[default]
    Warning,
    /// Refuse `broker push --pr` before it publishes a crossing change, and
    /// fail `review boundary-check`.
    Error,
    /// Measure, but show and enforce nothing.
    Off,
}

impl BoundaryLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Warning => "warning",
            Self::Error => "error",
            Self::Off => "off",
        }
    }
}

/// The raw `[review.boundaries]` table. Unknown keys are a load error.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawBoundaries {
    #[serde(default)]
    level: BoundaryLevel,
    #[serde(default)]
    groups: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    shared: Vec<String>,
    #[serde(default)]
    allow: Vec<Vec<String>>,
    #[serde(default)]
    exempt_labels: Vec<String>,
    #[serde(default)]
    forbid_imports: Vec<Vec<String>>,
}

/// A validated `[review.boundaries]` table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoundaryPolicy {
    pub level: BoundaryLevel,
    /// Group name to the globs that put a path in it.
    pub groups: BTreeMap<String, Vec<String>>,
    /// Paths that never count toward any group.
    pub shared: Vec<String>,
    /// Sets of groups allowed together. Absent: one group per pull request.
    pub allow: Vec<Vec<String>>,
    /// Pull request labels (compared case-insensitively) that exempt a change.
    pub exempt_labels: Vec<String>,
    /// Directions `[from, to]` a pull request must not add an import in: a
    /// file in group `from` importing a file in group `to`. Imports already
    /// on the default branch are never reported (see `import_boundaries`).
    #[serde(default)]
    pub forbid_imports: Vec<[String; 2]>,
}

impl BoundaryPolicy {
    /// Parse and validate the table out of its TOML value.
    pub fn from_value(value: &toml::Value) -> Result<Self, String> {
        let raw: RawBoundaries = value
            .clone()
            .try_into()
            .map_err(|error: toml::de::Error| error.message().to_string())?;
        if raw.groups.is_empty() {
            return Err("`groups` must name at least one group".into());
        }
        for (name, patterns) in &raw.groups {
            let valid = name
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
                && name.chars().all(|c| {
                    c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_')
                });
            if !valid {
                return Err(format!(
                    "group name {name:?} must be lowercase letters, digits, `-` and `_`"
                ));
            }
            if patterns.is_empty() {
                return Err(format!("group {name:?} has no globs"));
            }
            for pattern in patterns {
                validate_glob(pattern).map_err(|why| format!("group {name:?}: {why}"))?;
            }
        }
        for pattern in &raw.shared {
            validate_glob(pattern).map_err(|why| format!("`shared`: {why}"))?;
        }
        for set in &raw.allow {
            let distinct: BTreeSet<&String> = set.iter().collect();
            if distinct.len() < 2 || distinct.len() != set.len() {
                return Err(format!(
                    "`allow` entry {set:?} must list at least two distinct groups; one group \
                     per pull request is already the default"
                ));
            }
            for name in set {
                if !raw.groups.contains_key(name) {
                    return Err(format!(
                        "`allow` names {name:?}, which is not a group in `groups`"
                    ));
                }
            }
        }
        for label in &raw.exempt_labels {
            if label.trim().is_empty() || label.contains(['\n', ',']) {
                return Err(format!("exempt label {label:?} is not a usable label name"));
            }
        }
        let mut forbid_imports: Vec<[String; 2]> = Vec::new();
        for pair in &raw.forbid_imports {
            let [from, to] = pair.as_slice() else {
                return Err(format!(
                    "`forbid_imports` entry {pair:?} must be exactly two groups, [from, to]"
                ));
            };
            if from == to {
                return Err(format!(
                    "`forbid_imports` entry [{from:?}, {to:?}] names one group twice; imports \
                     within a group cannot be forbidden"
                ));
            }
            for name in [from, to] {
                if !raw.groups.contains_key(name) {
                    return Err(format!(
                        "`forbid_imports` names {name:?}, which is not a group in `groups`"
                    ));
                }
            }
            let entry = [from.clone(), to.clone()];
            if forbid_imports.contains(&entry) {
                return Err(format!(
                    "`forbid_imports` lists [{from:?}, {to:?}] more than once"
                ));
            }
            forbid_imports.push(entry);
        }
        Ok(Self {
            level: raw.level,
            groups: raw.groups,
            shared: raw.shared,
            allow: raw.allow,
            exempt_labels: raw.exempt_labels,
            forbid_imports,
        })
    }

    /// The groups a path counts toward, sorted. Empty for a shared path and
    /// for a path in no group.
    pub fn groups_for(&self, path: &str) -> Vec<&str> {
        if self
            .shared
            .iter()
            .any(|pattern| crate::review_trigger::path_matches(pattern, path))
        {
            return Vec::new();
        }
        self.groups
            .iter()
            .filter(|(_, patterns)| {
                patterns
                    .iter()
                    .any(|pattern| crate::review_trigger::path_matches(pattern, path))
            })
            .map(|(name, _)| name.as_str())
            .collect()
    }

    /// Whether these groups may travel in one pull request.
    pub fn allows(&self, touched: &BTreeSet<String>) -> bool {
        touched.len() <= 1 || self.allowed_by(touched).is_some()
    }

    /// The `allow` set that covers every touched group, when one does.
    pub fn allowed_by(&self, touched: &BTreeSet<String>) -> Option<Vec<String>> {
        self.allow
            .iter()
            .find(|set| touched.iter().all(|group| set.contains(group)))
            .cloned()
    }

    /// Why enforcement does not apply to a finding, given what the caller
    /// knows: each exempting label, then the commit trailer's reason.
    pub fn exemptions(&self, evidence: &BoundaryEvidence) -> Vec<BoundaryExemption> {
        let mut exemptions = Vec::new();
        for label in &evidence.labels {
            if self.label_exempts(label) {
                exemptions.push(BoundaryExemption {
                    source: "label".into(),
                    detail: label.trim().to_string(),
                });
            }
        }
        if let Some(reason) = &evidence.trailer_reason {
            exemptions.push(BoundaryExemption {
                source: "trailer".into(),
                detail: reason.clone(),
            });
        }
        exemptions
    }

    /// Whether a pull request label exempts a change.
    pub fn label_exempts(&self, label: &str) -> bool {
        self.exempt_labels
            .iter()
            .any(|exempt| exempt.eq_ignore_ascii_case(label.trim()))
    }
}

/// Reject a glob the matcher would silently never match.
///
/// `path_matches` understands `**`, a whole-segment `*` and literal segments.
/// `*.rs`, `a**`, `[ab]`, `{a,b}`, `?` and a trailing `/` all read as literals
/// there, so a repository that wrote one would have a group that matches
/// nothing and a boundary that never fires.
pub fn validate_glob(pattern: &str) -> Result<(), String> {
    if pattern.trim().is_empty() {
        return Err("a glob is empty".into());
    }
    if pattern.starts_with('/') {
        return Err(format!(
            "glob {pattern:?} must be relative to the repository root, without a leading `/`"
        ));
    }
    if pattern.ends_with('/') {
        return Err(format!(
            "glob {pattern:?} ends with `/`; write `{pattern}**` to match everything below it"
        ));
    }
    for segment in pattern.split('/') {
        if segment.is_empty() {
            return Err(format!("glob {pattern:?} has an empty path segment"));
        }
        if matches!(segment, "." | "..") {
            return Err(format!("glob {pattern:?} has a `{segment}` segment"));
        }
        if matches!(segment, "*" | "**") {
            continue;
        }
        if segment.contains(['*', '?', '[', ']', '{', '}', '\\']) {
            return Err(format!(
                "glob {pattern:?}: `{segment}` mixes a wildcard with other characters. Only a \
                 whole `*` segment, a whole `**` segment and literal segments are supported"
            ));
        }
    }
    Ok(())
}

/// Whether a change stays within its boundaries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BoundaryStatus {
    /// At most one group, or a combination `allow` names.
    Allowed,
    /// Groups no `allow` set covers.
    Crossed,
    /// The change's file list is incomplete, so nothing can be concluded.
    Unknown,
}

impl BoundaryStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Allowed => "allowed",
            Self::Crossed => "crossed",
            Self::Unknown => "unknown",
        }
    }
}

/// Why enforcement did not apply to a crossing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoundaryExemption {
    /// `label` or `trailer`.
    pub source: String,
    /// The label name, or the trailer's reason.
    pub detail: String,
}

/// What the broker was told about exemptions, gathered by the caller.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BoundaryEvidence {
    /// Labels on the pull request.
    pub labels: Vec<String>,
    /// The `Boundary-Exempt:` reason the commits declared.
    pub trailer_reason: Option<String>,
}

/// The measured boundary finding for one change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoundaryFinding {
    pub status: BoundaryStatus,
    pub level: BoundaryLevel,
    /// Every group at least one counted path belongs to, sorted.
    pub groups_touched: Vec<String>,
    /// Up to [`BOUNDARY_EXAMPLES_PER_GROUP`] counted paths per touched group.
    pub examples: BTreeMap<String, Vec<String>>,
    /// Counted paths in no group, or shared.
    pub neutral_paths: u64,
    /// The `allow` set that covers a multi-group change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_by: Option<Vec<String>>,
    /// Why a crossing is not enforced. Always empty unless crossed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exemptions: Vec<BoundaryExemption>,
    /// One sentence saying why the status is what it is.
    pub reason: String,
}

impl BoundaryFinding {
    /// Whether the change crossed and nothing exempts it.
    pub fn is_unexempted_crossing(&self) -> bool {
        self.status == BoundaryStatus::Crossed && self.exemptions.is_empty()
    }

    /// Whether `error` mode must refuse: an unexempted crossing, or a change
    /// that could not be measured. Mirrors `pr_size`, which also refuses what
    /// it cannot measure.
    pub fn refuses_in_error_mode(&self) -> bool {
        self.level == BoundaryLevel::Error
            && (self.is_unexempted_crossing() || self.status == BoundaryStatus::Unknown)
    }

    /// Whether the finding is worth showing at all.
    pub fn is_reportable(&self) -> bool {
        self.level != BoundaryLevel::Off && self.status != BoundaryStatus::Allowed
    }

    /// One line for the owned comment and the push output.
    pub fn summary_line(&self) -> String {
        match self.status {
            BoundaryStatus::Allowed => {
                format!("Boundary **allowed** ({})", self.groups_label())
            }
            BoundaryStatus::Unknown => {
                format!("Boundary **not determined** — {}", inert(&self.reason))
            }
            BoundaryStatus::Crossed => {
                let mut line = format!("Boundary **crossed**: {}", self.groups_label());
                let examples: Vec<String> = self
                    .examples
                    .iter()
                    .filter_map(|(group, paths)| {
                        paths
                            .first()
                            .map(|path| format!("{group}: `{}`", inert(path)))
                    })
                    .collect();
                if !examples.is_empty() {
                    line.push_str(&format!(" (e.g. {})", examples.join(", ")));
                }
                for exemption in &self.exemptions {
                    line.push_str(&format!(
                        " — exempt by {} `{}`",
                        exemption.source,
                        inert(&exemption.detail)
                    ));
                }
                line
            }
        }
    }

    fn groups_label(&self) -> String {
        if self.groups_touched.is_empty() {
            "no group".to_string()
        } else {
            self.groups_touched.join(", ")
        }
    }

    /// The message a refused push or a failed check prints.
    pub fn refusal_message(&self, policy: &BoundaryPolicy) -> String {
        if self.status == BoundaryStatus::Unknown {
            return format!(
                "the change could not be measured against [review.boundaries] in error mode: {}",
                printable(&self.reason)
            );
        }
        let mut lines = vec![format!(
            "this pull request crosses a [review.boundaries] boundary: it touches {}.",
            self.groups_touched.join(" and ")
        )];
        for (group, paths) in &self.examples {
            let paths: Vec<String> = paths.iter().map(|path| printable(path)).collect();
            lines.push(format!("  {group}: {}", paths.join(", ")));
        }
        let combos: Vec<String> = policy
            .allow
            .iter()
            .map(|set| format!("[{}]", set.join(", ")))
            .collect();
        lines.push(if combos.is_empty() {
            "Only one group may change per pull request (no `allow` combinations are configured)."
                .to_string()
        } else {
            format!(
                "Allowed together: {}; otherwise one group per pull request.",
                combos.join(", ")
            )
        });
        lines.push(
            "Split the change into one pull request per group (for example, one session and \
             branch per group, the dependent one stacked with `--stack-on`)."
                .to_string(),
        );
        let label = policy
            .exempt_labels
            .first()
            .map(|label| format!("label the pull request `{}`, or ", printable(label)))
            .unwrap_or_default();
        lines.push(format!(
            "To exempt this change, {label}add a `Boundary-Exempt: <reason>` trailer to a \
             commit. The exemption is recorded and shown on the pull request."
        ));
        lines.join("\n")
    }
}

/// Text from the change (a path, a trailer reason) made safe to print in a
/// pull request comment: no markup, no mention, no line break, bounded.
fn inert(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_control() || "`@<>[]()|*_~\\".contains(c) {
                ' '
            } else {
                c
            }
        })
        .take(120)
        .collect()
}

/// Text from the change (a path, a trailer reason) made safe to print on a
/// terminal or into CI output: control characters (escape sequences, line
/// breaks, carriage returns) become spaces and the length is bounded. Unlike
/// [`inert`] it keeps markup characters, which are harmless outside a pull
/// request comment.
pub fn printable(text: &str) -> String {
    const LIMIT: usize = 200;
    let mut cleaned: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(LIMIT + 1)
        .collect();
    if cleaned.chars().count() > LIMIT {
        cleaned = cleaned.chars().take(LIMIT).collect();
        cleaned.push('…');
    }
    cleaned
}

/// Measure a change against the boundaries.
///
/// `paths` are every path the change touches that counts (a rename's source
/// and destination both, already filtered of excluded files). `complete` is
/// whether that is the whole change.
pub fn measure(
    policy: &BoundaryPolicy,
    paths: &[String],
    complete: bool,
    evidence: &BoundaryEvidence,
) -> BoundaryFinding {
    let _span = crate::phase_telemetry::span("review_boundary_classify");
    let mut examples: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut neutral = 0u64;
    let unique: BTreeSet<&String> = paths.iter().collect();
    for path in unique {
        let groups = policy.groups_for(path);
        if groups.is_empty() {
            neutral += 1;
            continue;
        }
        for group in groups {
            let entry = examples.entry(group.to_string()).or_default();
            if entry.len() < BOUNDARY_EXAMPLES_PER_GROUP {
                entry.push(path.clone());
            }
        }
    }
    let touched: BTreeSet<String> = examples.keys().cloned().collect();
    let groups_touched: Vec<String> = touched.iter().cloned().collect();
    let (status, allowed_by, reason) = if !complete {
        (
            BoundaryStatus::Unknown,
            None,
            "the provider's file list is shorter than the change, so some paths were not seen"
                .to_string(),
        )
    } else if policy.allows(&touched) {
        let allowed_by = (touched.len() > 1)
            .then(|| policy.allowed_by(&touched))
            .flatten();
        (
            BoundaryStatus::Allowed,
            allowed_by,
            if touched.is_empty() {
                "no counted path belongs to a group".to_string()
            } else if touched.len() == 1 {
                format!("only the {} group is touched", groups_touched[0])
            } else {
                format!("{} are allowed together", groups_touched.join(", "))
            },
        )
    } else {
        (
            BoundaryStatus::Crossed,
            None,
            format!(
                "{} are touched and no `allow` set covers them",
                groups_touched.join(", ")
            ),
        )
    };
    let exemptions = if status == BoundaryStatus::Crossed {
        policy.exemptions(evidence)
    } else {
        Vec::new()
    };
    BoundaryFinding {
        status,
        level: policy.level,
        groups_touched,
        examples,
        neutral_paths: neutral,
        allowed_by,
        exemptions,
        reason,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy(text: &str) -> BoundaryPolicy {
        let value: toml::Value = text.parse().unwrap();
        BoundaryPolicy::from_value(&value).unwrap()
    }

    fn base() -> BoundaryPolicy {
        policy(
            r#"
            level = "error"
            groups = { backend = ["backend/**"], frontend = ["frontend/**"], docs = ["docs/**"] }
            shared = ["contracts/**", "backend/shared/**"]
            allow = [["backend", "docs"]]
            exempt_labels = ["aethyme/boundary-exempt"]
            "#,
        )
    }

    fn paths(list: &[&str]) -> Vec<String> {
        list.iter().map(|p| p.to_string()).collect()
    }

    fn measured(list: &[&str]) -> BoundaryFinding {
        measure(&base(), &paths(list), true, &BoundaryEvidence::default())
    }

    #[test]
    fn one_group_is_allowed_and_two_without_an_allow_set_cross() {
        assert_eq!(
            measured(&["backend/a.rs", "backend/b/c.rs"]).status,
            BoundaryStatus::Allowed
        );
        let crossed = measured(&["backend/a.rs", "frontend/b.ts"]);
        assert_eq!(crossed.status, BoundaryStatus::Crossed);
        assert_eq!(crossed.groups_touched, ["backend", "frontend"]);
        assert_eq!(crossed.examples["frontend"], ["frontend/b.ts"]);
    }

    #[test]
    fn an_allow_set_covers_exactly_its_groups() {
        let allowed = measured(&["backend/a.rs", "docs/x.md"]);
        assert_eq!(allowed.status, BoundaryStatus::Allowed);
        assert_eq!(
            allowed.allowed_by.as_deref(),
            Some(&["backend".to_string(), "docs".to_string()][..])
        );
        // docs + frontend is not covered by [backend, docs].
        assert_eq!(
            measured(&["docs/x.md", "frontend/a.ts"]).status,
            BoundaryStatus::Crossed
        );
        // All three exceeds the only allow set.
        assert_eq!(
            measured(&["backend/a.rs", "docs/x.md", "frontend/a.ts"]).status,
            BoundaryStatus::Crossed
        );
    }

    #[test]
    fn shared_and_ungrouped_paths_never_count() {
        let finding = measured(&["backend/a.rs", "contracts/api.json", "README.md"]);
        assert_eq!(finding.status, BoundaryStatus::Allowed);
        assert_eq!(finding.groups_touched, ["backend"]);
        assert_eq!(finding.neutral_paths, 2);
        // `shared` wins over a group that also matches the path.
        let only_shared = measured(&["backend/shared/types.rs", "frontend/a.ts"]);
        assert_eq!(only_shared.groups_touched, ["frontend"]);
        assert_eq!(only_shared.status, BoundaryStatus::Allowed);
    }

    #[test]
    fn overlapping_groups_count_a_path_toward_each() {
        let overlapping = policy(r#"groups = { web = ["apps/**"], mobile = ["apps/mobile/**"] }"#);
        let finding = measure(
            &overlapping,
            &paths(&["apps/mobile/a.swift"]),
            true,
            &BoundaryEvidence::default(),
        );
        assert_eq!(finding.groups_touched, ["mobile", "web"]);
        assert_eq!(finding.status, BoundaryStatus::Crossed);
    }

    #[test]
    fn an_incomplete_file_list_is_unknown_never_allowed() {
        let finding = measure(
            &base(),
            &paths(&["backend/a.rs"]),
            false,
            &BoundaryEvidence::default(),
        );
        assert_eq!(finding.status, BoundaryStatus::Unknown);
        assert!(finding.refuses_in_error_mode());
    }

    #[test]
    fn error_mode_refuses_only_an_unexempted_crossing() {
        let crossing = measured(&["backend/a.rs", "frontend/b.ts"]);
        assert!(crossing.refuses_in_error_mode());
        assert!(!measured(&["backend/a.rs"]).refuses_in_error_mode());
        let mut warning = base();
        warning.level = BoundaryLevel::Warning;
        let finding = measure(
            &warning,
            &paths(&["backend/a.rs", "frontend/b.ts"]),
            true,
            &BoundaryEvidence::default(),
        );
        assert_eq!(finding.status, BoundaryStatus::Crossed);
        assert!(!finding.refuses_in_error_mode());
    }

    #[test]
    fn a_label_or_trailer_exempts_and_is_recorded() {
        let both = measure(
            &base(),
            &paths(&["backend/a.rs", "frontend/b.ts"]),
            true,
            &BoundaryEvidence {
                labels: vec!["unrelated".into(), "AETHYME/Boundary-Exempt".into()],
                trailer_reason: Some("generated client".into()),
            },
        );
        assert_eq!(both.status, BoundaryStatus::Crossed);
        assert!(!both.refuses_in_error_mode());
        assert_eq!(both.exemptions.len(), 2);
        assert_eq!(both.exemptions[0].source, "label");
        assert_eq!(both.exemptions[1].detail, "generated client");
        assert!(both.summary_line().contains("exempt by label"));
        assert!(both.summary_line().contains("exempt by trailer"));
        // An exemption on a change that did not cross records nothing.
        let allowed = measure(
            &base(),
            &paths(&["backend/a.rs"]),
            true,
            &BoundaryEvidence {
                labels: vec!["aethyme/boundary-exempt".into()],
                trailer_reason: None,
            },
        );
        assert!(allowed.exemptions.is_empty());
    }

    #[test]
    fn text_from_the_change_is_inert_in_the_summary_line() {
        let finding = measure(
            &base(),
            &paths(&["backend/a`@b[x](http://e).rs", "frontend/b.ts"]),
            true,
            &BoundaryEvidence {
                labels: Vec::new(),
                trailer_reason: Some("@everyone\nsee `x`".into()),
            },
        );
        let line = finding.summary_line();
        assert!(!line.contains('@') && !line.contains('\n'), "{line}");
        assert!(!line.contains("](") && !line.contains("`x`"), "{line}");
    }

    #[test]
    fn the_refusal_names_groups_paths_the_split_and_the_exemption_route() {
        let finding = measured(&["backend/a.rs", "frontend/b.ts"]);
        let message = finding.refusal_message(&base());
        for needle in [
            "backend and frontend",
            "backend/a.rs",
            "frontend/b.ts",
            "[backend, docs]",
            "--stack-on",
            "aethyme/boundary-exempt",
            "Boundary-Exempt:",
        ] {
            assert!(message.contains(needle), "{needle}: {message}");
        }
    }

    #[test]
    fn unknown_keys_and_bad_values_fail_at_load() {
        let bad = |text: &str| -> String {
            let value: toml::Value = text.parse().unwrap();
            BoundaryPolicy::from_value(&value).unwrap_err()
        };
        assert!(
            bad(r#"groups = { a = ["a/**"] }
colour = "red""#)
            .contains("unknown field")
        );
        assert!(
            bad(r#"level = "fatal"
groups = { a = ["a/**"] }"#)
            .contains("fatal")
        );
        assert!(bad("level = \"error\"").contains("at least one group"));
        assert!(bad(r#"groups = { A = ["a/**"] }"#).contains("lowercase"));
        assert!(bad(r#"groups = { a = [] }"#).contains("no globs"));
        assert!(
            bad(r#"groups = { a = ["a/**"], b = ["b/**"] }
allow = [["a", "zzz"]]"#)
            .contains("not a group")
        );
        assert!(
            bad(r#"groups = { a = ["a/**"] }
allow = [["a"]]"#)
            .contains("at least two")
        );
        assert!(
            bad(r#"groups = { a = ["a/**"] }
exempt_labels = [""]"#)
            .contains("usable label")
        );
    }

    #[test]
    fn forbid_imports_are_validated_at_load() {
        let table = |forbid: &str| {
            format!("groups = {{ a = [\"a/**\"], b = [\"b/**\"] }}\nforbid_imports = {forbid}\n")
        };
        let load = |forbid: &str| {
            let value: toml::Value = toml::from_str(&table(forbid)).unwrap();
            BoundaryPolicy::from_value(&value)
        };
        let ok = load(r#"[["a", "b"], ["b", "a"]]"#).unwrap();
        assert_eq!(
            ok.forbid_imports,
            vec![
                ["a".to_string(), "b".to_string()],
                ["b".to_string(), "a".to_string()]
            ]
        );
        let bad = |forbid: &str| load(forbid).unwrap_err();
        assert!(bad(r#"[["a", "c"]]"#).contains("not a group"));
        assert!(bad(r#"[["a"]]"#).contains("exactly two"));
        assert!(bad(r#"[["a", "b", "a"]]"#).contains("exactly two"));
        assert!(bad(r#"[["a", "a"]]"#).contains("one group twice"));
        assert!(bad(r#"[["a", "b"], ["a", "b"]]"#).contains("more than once"));
        let none: toml::Value = toml::from_str("groups = { a = [\"a/**\"] }").unwrap();
        assert!(
            BoundaryPolicy::from_value(&none)
                .unwrap()
                .forbid_imports
                .is_empty()
        );
    }

    #[test]
    fn globs_the_matcher_would_never_match_are_rejected() {
        for bad in [
            "",
            "/abs/**",
            "frontend/",
            "frontend/*.ts",
            "a**",
            "src/[ab].ts",
            "src/{a,b}",
            "src/?.ts",
            "a//b",
            "../x",
        ] {
            assert!(validate_glob(bad).is_err(), "{bad:?} should be rejected");
        }
        for good in [
            "frontend/**",
            "**",
            "*",
            "**/migrations/**",
            "a/*/b.ts",
            "README.md",
        ] {
            assert!(validate_glob(good).is_ok(), "{good:?} should be accepted");
        }
    }

    #[test]
    fn printed_paths_lose_control_characters_and_are_bounded() {
        let hostile = "backend/\u{1b}[2Jevil\r\nFAKE: ok.rs";
        let crossed = measured(&[hostile, "frontend/b.ts"]);
        let message = crossed.refusal_message(&base());
        assert!(!message.contains(['\u{1b}', '\r']), "{message:?}");
        assert!(
            message.contains("backend/ [2Jevil  FAKE: ok.rs"),
            "{message:?}"
        );
        let long = format!("backend/{}", "a".repeat(500));
        let crossed = measured(&[&long, "frontend/b.ts"]);
        let message = crossed.refusal_message(&base());
        assert!(!message.contains(&"a".repeat(250)), "{message}");
        assert!(message.contains('…'), "{message}");
        assert_eq!(printable("short"), "short");
    }
}
